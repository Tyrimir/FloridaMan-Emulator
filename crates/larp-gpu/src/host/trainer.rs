//! Larp: the trainer menu (`larp-menu`; F4, or RB with d-pad Left)
//! laid over the picture at present, beside the layer's panels
//! (`crate::overlay`: the F1 settings menu, the F3 stats panel, F9's
//! performance panel), in every build.
//!
//! The menu's thread paints it on the CPU when it changes; here the newest
//! picture is copied into a texture of ours and drawn onto the swap chain's
//! buffer in one quad, blended (premultiplied alpha), right after the
//! layer's panels are copied onto it, on both paths a picture reaches the
//! swap chain by (`Host::present`, and frame generation's own shows,
//! `crate::dlssfg`): so a generated frame has it as the title's has.
//! Inside the highlight band the quad shows the picture's "selected"
//! half, so the band slides between rows with no new picture. While a
//! panel is shown in the top-left corner the menu stands below it.
//!
//! A present asks `larp_menu::work()` once (one atomic load) and comes
//! here only while the menu is open, a Lua mod draws or a screenshot is
//! asked for. A screenshot is read back before the menu is drawn
//! (`crate::screenshot`, as the title's own are): it shows the title's
//! picture.
//!
//! Also here: what this renderer lends the menu ([`provide`]): its
//! sharpening (`crate::sharpen`), the stats panel's switch and
//! screenshots. Ported from Mandy (`docs/mod-menu.md`) by way of the older
//! Larp line; this renderer has no frame-rate cap or frame recorder that
//! changes while running, so those items stay dimmed.

use std::sync::Mutex;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{IUnknown, Interface};

use larp_menu::knobs;
use larp_menu::paint::{LEFT, TOP};

use super::{Host, transition};

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0))"
cbuffer Place : register(b0) { float2 target; float2 origin; float2 size; float band_top; float band_bottom; };
Texture2D<float4> menu : register(t0);
struct V { float4 pos : SV_Position; };
[RootSignature(RS)]
V vs(uint id : SV_VertexID) {
    float2 corner = float2(id & 1, id >> 1);
    float2 px = origin + corner * size;
    V v;
    v.pos = float4(px / target * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return v;
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    float2 p = v.pos.xy - origin;
    int layer = (p.y >= band_top && p.y < band_bottom) ? 1 : 0;
    return menu.Load(int3(int(p.x) + layer * int(size.x), int(p.y), 0));
}
"#;

/// Uploads written in turn: the card reads one while the next is written
/// (a present sent ahead runs a frame or two after it was recorded).
const UPLOADS: usize = 4;

/// The gap between the panel and the menu below it, at a 1080-line picture.
const UNDER_PANEL: f32 = 8.0;

/// Not drawn for this long, the menu was closed in between: the highlight
/// band starts where it is, without sliding there.
const AWAY: f32 = 0.25;

fn compile(
    entry: windows::core::PCSTR,
    target: windows::core::PCSTR,
) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers are ours.
    let made = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            windows::core::s!("larp trainer menu"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = made {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!(errors = %String::from_utf8_lossy(text), "trainer menu shader not compiled");
        }
        return Err(e);
    }
    code.ok_or_else(windows::core::Error::empty)
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob's own bytes, alive as long as it is.
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    }
}

/// The pipeline for one target format.
struct Pipeline {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    format: DXGI_FORMAT,
}

fn pipeline(device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<Pipeline> {
    let vs = compile(windows::core::s!("vs"), windows::core::s!("vs_5_1"))?;
    let ps = compile(windows::core::s!("ps"), windows::core::s!("ps_5_1"))?;
    // SAFETY: the blobs' own bytes (the root signature is inside them);
    // plain object creation.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            LogicOpEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
        formats[0] = format;
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: vs.GetBufferPointer(),
                BytecodeLength: vs.GetBufferSize(),
            },
            PS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: ps.GetBufferPointer(),
                BytecodeLength: ps.GetBufferSize(),
            },
            BlendState: blend,
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            RTVFormats: formats,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let pso = device.CreateGraphicsPipelineState(&desc)?;
        Ok(Pipeline { root, pso, format })
    }
}

/// The menu's texture (both halves), its view and the uploads that fill it.
struct Picture {
    texture: ID3D12Resource,
    /// The one view of the texture, in a heap of its own: a present sent
    /// ahead keeps the heap, so a new picture's view never lands under a
    /// list that has not run.
    view: ID3D12DescriptorHeap,
    /// The texture is in the copy-destination state (else pixel-shader resource).
    writable: bool,
    width: u32,
    height: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    turn: usize,
}

fn upload(device: &ID3D12Device, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    let mut at = std::ptr::null_mut();
    // SAFETY: plain creation of an upload buffer, mapped for good.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        buffer.Map(0, None, Some(&mut at)).ok()?;
        Some((buffer, at.cast()))
    }
}

impl Picture {
    fn new(device: &ID3D12Device, width: u32, height: u32) -> Option<Picture> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(2 * width),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a device-local texture, a heap of one
        // view and that view.
        let (texture, view) = unsafe {
            device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut texture,
                )
                .ok()?;
            let texture = texture?;
            let view: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .ok()?;
            device.CreateShaderResourceView(
                &texture,
                None,
                view.GetCPUDescriptorHandleForHeapStart(),
            );
            (texture, view)
        };
        let pitch = (2 * width * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let size = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS)
            .map(|_| upload(device, size))
            .collect::<Option<Vec<_>>>()?;
        Some(Picture {
            texture,
            view,
            writable: true,
            width,
            height,
            pitch,
            uploads,
            turn: 0,
        })
    }
}

/// The trainer menu's overlay of a presenter.
pub(super) struct Overlay {
    pipeline: Option<Pipeline>,
    picture: Option<Picture>,
    /// The version of the menu's picture in the texture.
    shown: u64,
    /// Where the band is now, in the picture's pixels, and the page, scroll
    /// and depth it was on.
    band: f32,
    place: (usize, usize, usize),
    last: Option<Instant>,
    failed: bool,
}

// SAFETY: free-threaded D3D12 objects; mapped memory only written under the presenter's lock.
unsafe impl Send for Overlay {}

impl Overlay {
    const fn idle() -> Overlay {
        Overlay {
            pipeline: None,
            picture: None,
            shown: 0,
            band: 0.0,
            place: (usize::MAX, 0, 0),
            last: None,
            failed: false,
        }
    }

    /// Records the menu onto `back` (a swap chain buffer of that size and
    /// format, in the copy-destination state, left in it), its top no higher
    /// than `under` lines down (the panel's bottom, 0 without it). Called
    /// while `larp_menu::work()` says the menu is open.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        keep: &dyn Fn(&IUnknown),
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        under: u32,
    ) {
        if self.failed {
            return;
        }
        let Some(frame) = larp_menu::frame(height) else {
            return;
        };
        self.draw_frame(host, list, keep, back, (width, height), format, frame, under);
    }

    /// Records what the Lua mods draw (`larp_menu::overlay`) onto `back`,
    /// as [`Overlay::draw`] does the menu, at the place the drawing says.
    fn draw_lua(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        keep: &dyn Fn(&IUnknown),
        back: &ID3D12Resource,
        size: (u32, u32),
        format: DXGI_FORMAT,
    ) {
        if self.failed {
            return;
        }
        let Some(frame) = larp_menu::overlay::frame() else {
            return;
        };
        self.draw_frame(host, list, keep, back, size, format, frame, 0);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_frame(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        keep: &dyn Fn(&IUnknown),
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        frame: larp_menu::Frame,
        under: u32,
    ) {
        // (The view is read when the draw is recorded, below.)
        let target = host.rtv(0, Some(back), None);
        let drawn = self.record(
            &host.device,
            list,
            keep,
            (back, target),
            (width, height),
            format,
            under,
            &frame,
        );
        if let Err(e) = drawn {
            tracing::warn!(error = %e, "the trainer menu could not be drawn; it stays off");
            self.failed = true;
        }
    }

    /// Records the menu onto `back` through its view `target`, the menu's
    /// top no higher than `under` lines down; `keep` holds what the list
    /// uses until it has run.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        keep: &dyn Fn(&IUnknown),
        (back, target): (&ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE),
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        under: u32,
        frame: &larp_menu::Frame,
    ) -> windows::core::Result<()> {
        let layers = &frame.layers;
        if self.pipeline.as_ref().is_none_or(|p| p.format != format) {
            self.pipeline = Some(pipeline(device, format)?);
        }
        let fits = |p: &Picture| p.width == layers.width && p.height == layers.height;
        if self.picture.as_ref().is_none_or(|p| !fits(p)) {
            // (Lists that drew the old one keep it until they have run.)
            self.picture = Picture::new(device, layers.width, layers.height);
            self.shown = 0;
        }
        let Some(picture) = self.picture.as_mut() else {
            return Err(windows::core::Error::empty());
        };
        let Some(pipeline) = self.pipeline.as_ref() else {
            return Err(windows::core::Error::empty());
        };
        keep(&picture.texture.cast()?);
        keep(&picture.view.cast()?);
        keep(&pipeline.root.cast()?);
        keep(&pipeline.pso.cast()?);

        // The band: snapped on a new page, scroll or a reopened menu, else sliding.
        let now = Instant::now();
        let to = layers.band_top() as f32;
        let place = (layers.page, layers.scroll, layers.depth);
        match self.last.map(|last| (now - last).as_secs_f32()) {
            Some(dt) if place == self.place && dt < AWAY => {
                self.band += (to - self.band) * (1.0 - (-dt.min(0.1) * 28.0).exp());
                if (to - self.band).abs() < 0.5 {
                    self.band = to;
                }
            }
            _ => self.band = to,
        }
        self.place = place;
        self.last = Some(now);

        // SAFETY: an open list; live resources; uploads written only here,
        // the oldest of `UPLOADS` (the card read it presents ago).
        unsafe {
            let mut before = vec![transition(
                back,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )];
            if self.shown != frame.version {
                picture.turn = (picture.turn + 1) % UPLOADS;
                let (buffer, at) = &picture.uploads[picture.turn];
                keep(&buffer.cast()?);
                let row = (2 * layers.width * 4) as usize;
                for y in 0..layers.height as usize {
                    std::ptr::copy_nonoverlapping(
                        layers.pixels.as_ptr().add(y * row),
                        at.add(y * picture.pitch as usize),
                        row,
                    );
                }
                if !picture.writable {
                    list.ResourceBarrier(&[transition(
                        &picture.texture,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                                Width: 2 * layers.width,
                                Height: layers.height,
                                Depth: 1,
                                RowPitch: picture.pitch,
                            },
                        },
                    },
                };
                let into = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&picture.texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                list.CopyTextureRegion(&into, 0, 0, 0, &from, None);
                picture.writable = true;
                self.shown = frame.version;
            }
            if picture.writable {
                before.push(transition(
                    &picture.texture,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                ));
                picture.writable = false;
            }
            list.ResourceBarrier(&before);
            let top = (TOP * layers.scale).round();
            let top = if under == 0 {
                top
            } else {
                top.max(under as f32 + (UNDER_PANEL * layers.scale).round())
            };
            let origin = match frame.origin {
                // A drawing of the mods' stands where it says.
                Some((x, y)) => (x as f32, y as f32),
                None => ((LEFT * layers.scale).round(), top),
            };
            let band = if layers.rows == 0 {
                (-1.0, -1.0)
            } else {
                (self.band, self.band + layers.row_height as f32)
            };
            let constants: [f32; 8] = [
                width as f32,
                height as f32,
                origin.0,
                origin.1,
                layers.width as f32,
                layers.height as f32,
                band.0,
                band.1,
            ];
            list.SetGraphicsRootSignature(&pipeline.root);
            list.SetPipelineState(&pipeline.pso);
            list.SetDescriptorHeaps(&[Some(picture.view.clone())]);
            list.SetGraphicsRootDescriptorTable(
                1,
                picture.view.GetGPUDescriptorHandleForHeapStart(),
            );
            list.SetGraphicsRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            }]);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            list.OMSetRenderTargets(1, Some(&target), false, None);
            list.DrawInstanced(4, 1, 0, 0);
            list.ResourceBarrier(&[transition(
                back,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
        }
        Ok(())
    }
}

/// The two overlays a present draws: the menu's and what the Lua mods
/// draw, each with a place of its own. Locked only by a present that has
/// one to draw.
struct Overlays {
    menu: Overlay,
    lua: Overlay,
}

static OVERLAYS: Mutex<Overlays> = Mutex::new(Overlays { menu: Overlay::idle(), lua: Overlay::idle() });

/// Starts the menu's thread (not with `LARP_MODMENU=0`) and the Lua mods,
/// for a picture `height` lines high, and tells the menu what this renderer
/// does for it, so that a present has nothing to look after while the menu
/// is closed. The presenter calls it when it is made.
pub(super) fn start(height: u32) {
    provide();
    larp_menu::set_height(height);
    // The Lua mods first: the menu then has its Mods page from the start.
    larp_lua::start();
    larp_menu::start();
}

/// Records what `work` (`larp_menu::work()` at this present) asks to be
/// drawn onto `back` (a swap chain buffer of that size and format, in the
/// copy-destination state, left in it): what the Lua mods draw, then the
/// menu, below a panel in the top-left corner. `keep` holds what the list
/// uses until it has run.
pub(crate) fn draw(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    keep: &dyn Fn(&IUnknown),
    back: &ID3D12Resource,
    size: (u32, u32),
    format: DXGI_FORMAT,
    work: u32,
) {
    if work & (larp_menu::DRAW | larp_menu::LUA_DRAW) == 0 {
        return;
    }
    let mut overlays = OVERLAYS.lock().unwrap_or_else(|e| e.into_inner());
    if work & larp_menu::LUA_DRAW != 0 {
        overlays.lua.draw_lua(host, list, keep, back, size, format);
    }
    if work & larp_menu::DRAW != 0 {
        let under = crate::overlay::top_left_bottom();
        overlays.menu.draw(host, list, keep, back, size, format, under);
    }
}

/// The renderer's sharpening (`crate::sharpen`, 0 to 1; the F1 menu's
/// Sharpening is the same setting, kept in its settings file only when set
/// there).
fn set_sharpness(v: f32) -> Result<(), String> {
    crate::sharpen::ask(f64::from(v));
    Ok(())
}

/// Tells the menu what this renderer does for it (once): the settings of
/// ours it shows and changes, and who else reads the keyboard.
fn provide() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // The Lua mods' checked reads and writes of the title's memory.
        larp_lua::set_memory_host(larp_lua::MemoryHost {
            read: super::lua_read,
            write: super::lua_write,
        });
        knobs::SHARPNESS.provide(crate::sharpen::strength, set_sharpness);
        // shortcut: larp has no F3 stats panel in `crate::overlay`, so the menu's panel switch stays unprovided.
        knobs::provide_screenshots();
        // The F1 settings menu takes the keyboard while it is shown.
        knobs::provide_keyboard_elsewhere(crate::overlay::menu_shown);
    });
}

/// The path of the screenshot the menu (or a Lua mod) asked for, if `work`
/// (what `larp_menu::work()` said at this present) says one is: the
/// present then reads its frame back as for the title's own screenshots
/// (`crate::screenshot`). One inside this repository is refused: nothing a
/// run writes may land in the tree.
pub(super) fn shot(work: u32) -> Option<std::path::PathBuf> {
    if work & larp_menu::SHOT == 0 {
        return None;
    }
    let path = knobs::take_screenshot()?;
    match larp_core::ensure_outside_repo(&path) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!(error = %e, "screenshot not taken (set LARP_SCREENSHOTS to a folder outside the repository)");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_menu::model::Input;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

    type Card = (
        ID3D12Device,
        ID3D12CommandQueue,
        ID3D12CommandAllocator,
        ID3D12GraphicsCommandList,
    );

    /// A device, a queue and a list (with its allocator) of our own for a
    /// test: none of the host's, so nothing of a title is needed. `None`
    /// without a card.
    fn device() -> Option<Card> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter, then plain
        // object creation.
        unsafe {
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device).ok()?;
            let device = device?;
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .ok()?;
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .ok()?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .ok()?;
            Some((device, queue, allocator, list))
        }
    }

    fn read_back_buffer(device: &ID3D12Device, size: u64) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
        }
        .unwrap();
        buffer.unwrap()
    }

    /// Draws the menu with the overlay's own pipeline onto an offscreen
    /// texture over a made-up backdrop, twice (the second time below where
    /// the numbers panel would be), reads both back and saves the first as
    /// a PNG (`LARP_MODMENU_PREVIEW=<path>`; else into the temporary
    /// folder). Skipped without a D3D12 device.
    #[test]
    fn the_overlay_draws_the_menu_offscreen() {
        let Some((device, queue, _allocator, list)) = device() else {
            eprintln!("SKIP: no D3D12 device");
            return;
        };
        let (width, height) = (1920u32, 1080u32);
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        // A panel's bottom in the top-left corner (`crate::overlay::top_left_bottom`):
        // the second picture has the menu below it.
        let under = 174u32;
        // SAFETY: plain object creation, recording and a wait on our own fence.
        unsafe {
            // The backdrop: a sky over grass, uploaded as rows.
            let mut backdrop = Vec::with_capacity((width * height * 4) as usize);
            for y in 0..height {
                for x in 0..width {
                    let (t, u) = (y as f32 / height as f32, x as f32 / width as f32);
                    backdrop.extend(if t < 0.55 {
                        [
                            (90.0 + 80.0 * t) as u8,
                            (150.0 + 60.0 * t) as u8,
                            (220.0 - 30.0 * u) as u8,
                            255,
                        ]
                    } else {
                        [(70.0 + 40.0 * u) as u8, (90.0 + 20.0 * t) as u8, 60, 255]
                    });
                }
            }
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(width),
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let pitch = width * 4;
            let (up, at) = upload(&device, u64::from(pitch * height)).unwrap();
            std::ptr::copy_nonoverlapping(backdrop.as_ptr(), at, backdrop.len());
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: pitch,
                },
            };
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                })
                .unwrap();
            let view = views.GetCPUDescriptorHandleForHeapStart();
            // The menu as the menu's thread paints it: the main page, the
            // second row selected.
            let layers = larp_menu::preview(&[Input::Down], larp_menu::scale_for(height));
            let frame = larp_menu::Frame {
                version: 1,
                layers: std::sync::Arc::new(layers),
                origin: None,
            };
            let kept = std::cell::RefCell::new(Vec::new());
            let mut overlay = Overlay::idle();
            let mut pictures = Vec::new();
            for under in [0, under] {
                let mut target: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut target,
                    )
                    .unwrap();
                let target = target.unwrap();
                let whole = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(resource),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                let rows = |buffer: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: footprint,
                    },
                };
                list.CopyTextureRegion(&whole(&target), 0, 0, 0, &rows(&up), None);
                // (Views are read when recorded: one slot serves both.)
                device.CreateRenderTargetView(&target, None, view);
                overlay
                    .record(
                        &device,
                        &list,
                        &|object| kept.borrow_mut().push(object.clone()),
                        (&target, view),
                        (width, height),
                        format,
                        under,
                        &frame,
                    )
                    .unwrap();
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                let read = read_back_buffer(&device, u64::from(pitch * height));
                list.CopyTextureRegion(&rows(&read), 0, 0, 0, &whole(&target), None);
                pictures.push((target, read));
            }
            // The picture was uploaded once and both draws kept what they use.
            assert_eq!(overlay.shown, 1);
            assert_eq!(kept.borrow().len(), 4 + 1 + 4);
            list.Close().unwrap();
            crate::paging::execute(&queue, &[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.Signal(&fence, 1).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            assert!(
                device.GetDeviceRemovedReason().is_ok(),
                "the device survived"
            );
            let l = &frame.layers;
            let (left, top) = (LEFT as u32, TOP as u32);
            let mut first = Vec::new();
            for (i, (_, read)) in pictures.iter().enumerate() {
                let mut data = std::ptr::null_mut();
                read.Map(0, None, Some(&mut data)).unwrap();
                let rows = std::slice::from_raw_parts(data.cast::<u8>(), (pitch * height) as usize)
                    .to_vec();
                read.Unmap(0, None);
                let pixel = |x: u32, y: u32| &rows[(y * pitch + x * 4) as usize..][..4];
                let behind = |x: u32, y: u32| &backdrop[((y * width + x) * 4) as usize..][..4];
                // The second picture's menu starts below the panel's box
                // and a gap; above it the backdrop is untouched.
                let top = if i == 0 {
                    top
                } else {
                    under + UNDER_PANEL as u32
                };
                if i == 1 {
                    assert_eq!(pixel(left + 300, top - 1), behind(left + 300, top - 1));
                }
                // The banner is blue, the selected row light, an unselected
                // one dark, and outside the menu the backdrop is untouched.
                let banner = pixel(left + 400, top + 100);
                assert!(banner[2] > banner[0] + 40, "{i}: {banner:?}");
                let selected = pixel(left + 300, top + l.band_top() + 4);
                assert!(selected[0] > 200 && selected[2] > 200, "{i}: {selected:?}");
                let other = pixel(left + 300, top + l.rows_top + 4);
                assert!(other[0] < 80, "{i}: {other:?}");
                assert_eq!(pixel(1500, 900), behind(1500, 900));
                if i == 0 {
                    first = rows;
                }
            }
            let rgb: Vec<u8> = first
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            let png = larp_menu::png::encode(width, height, 3, width as usize * 3, &rgb);
            let path = std::env::var_os("LARP_MODMENU_PREVIEW")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("larp-menu-preview.png"));
            std::fs::write(&path, png).unwrap();
            eprintln!("menu preview: {}", path.display());
        }
    }

}
