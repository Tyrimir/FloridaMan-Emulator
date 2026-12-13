//! Read-only title textures made resident off the title's thread
//! (on by default; `LARP_ASYNC_RESIDENT=0` turns it off).
//!
//! A committed texture is resident when `CreateCommittedResource` returns:
//! on a card short of video memory the driver first evicts to make room,
//! and the title's thread waits for that paging inside the call (the 1–2 s
//! freezes reported in gunfights on 12 GB cards, when aiming streams in
//! sharper textures). Made with `D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT`
//! and handed to `ID3D12Device3::EnqueueMakeResident`, the paging runs on
//! the driver's paging queue and the creation returns at once.
//!
//! The GPU must not touch such a texture before its paging fence passes:
//! - every host submission goes through [`execute`], which first makes its
//!   queue wait (on the GPU) for each texture still being paged in
//!   (`pipeline_sources` keeps any other `ExecuteCommandLists` out);
//! - a view written where a list already sent may read it waits on the CPU
//!   ([`settle`]) — no longer than the creation would have.
//!
//! Only textures that are no target, depth or unordered texture qualify,
//! only committed ones (heaps of ours are resident), and a host that
//! refuses any step gets the texture made resident, as before.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

/// A fence of ours for the paging queue, and the last value it was asked.
struct PagingFence {
    fence: ID3D12Fence,
    value: u64,
}

/// A texture being paged in: resident once `fence` reaches `value`.
struct Pending {
    resource: ID3D12Resource,
    fence: ID3D12Fence,
    value: u64,
    /// The queues (their pointers) told to wait for it already.
    waited: Vec<usize>,
}

struct Paging {
    free: Vec<PagingFence>,
    pending: Vec<Pending>,
}

static DEVICE: OnceLock<Option<ID3D12Device3>> = OnceLock::new();
static PAGING: Mutex<Paging> = Mutex::new(Paging { free: Vec::new(), pending: Vec::new() });
/// `PAGING.pending.len()`, read without the lock on every submission.
static PENDING: AtomicU64 = AtomicU64::new(0);
/// Textures paged asynchronously, enqueues refused, views that waited,
/// queue waits.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn paging() -> std::sync::MutexGuard<'static, Paging> {
    PAGING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The heap flag for a committed read-only texture: not resident where
/// asked for and the device can page it in itself.
pub(crate) fn texture_heap_flag(device: &ID3D12Device) -> D3D12_HEAP_FLAGS {
    let paging = DEVICE.get_or_init(|| {
        if !larp_core::switch::asked("LARP_ASYNC_RESIDENT").unwrap_or(true) {
            return None;
        }
        let device3 = device.cast::<ID3D12Device3>();
        tracing::info!(
            on = device3.is_ok(),
            "residency: read-only textures made resident by the paging queue (LARP_ASYNC_RESIDENT)"
        );
        device3.ok()
    });
    if paging.is_some() { D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT } else { D3D12_HEAP_FLAG_NONE }
}

/// Hands `resource`, made not resident, to the paging queue. False: refused
/// (the caller makes it again, resident). Call before anything else can see
/// the texture.
pub(crate) fn enqueue(device: &ID3D12Device, resource: &ID3D12Resource) -> bool {
    match DEVICE.get() {
        Some(Some(paging_device)) => enqueue_with(device, paging_device, resource),
        _ => false,
    }
}

fn enqueue_with(device: &ID3D12Device, paging_device: &ID3D12Device3, resource: &ID3D12Resource) -> bool {
    let Ok(pageable) = resource.cast::<ID3D12Pageable>() else {
        return false;
    };
    // Creation and the enqueue can enter the driver: outside the lock the
    // submissions take.
    let free = paging().free.pop();
    let mut f = match free {
        Some(f) => f,
        // SAFETY: a plain creation.
        None => match unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) } {
            Ok(fence) => PagingFence { fence, value: 0 },
            Err(_) => {
                COUNTS[1].fetch_add(1, Ordering::Relaxed);
                return false;
            }
        },
    };
    let value = f.value + 1;
    // SAFETY: a live pageable of the device and a fence of ours that only
    // this enqueue signals; the paging queue signals `value` once resident.
    let asked = unsafe { paging_device.EnqueueMakeResident(D3D12_RESIDENCY_FLAG_NONE, &[Some(pageable)], &f.fence, value) };
    let mut p = paging();
    if let Err(e) = asked {
        p.free.push(f);
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(error = %e, "residency: EnqueueMakeResident refused; that texture made resident at its creation (said once)");
        }
        return false;
    }
    f.value = value;
    p.pending.push(Pending { resource: resource.clone(), fence: f.fence, value, waited: Vec::new() });
    PENDING.store(p.pending.len() as u64, Ordering::Release);
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    true
}

/// Takes out the textures now resident, their fences back for the next
/// enqueues; their references go to `retired`, released outside the lock.
fn prune(p: &mut Paging, retired: &mut Vec<ID3D12Resource>) {
    let mut i = 0;
    while i < p.pending.len() {
        // SAFETY: a plain query (`u64::MAX` once the device is removed).
        if unsafe { p.pending[i].fence.GetCompletedValue() } >= p.pending[i].value {
            let done = p.pending.swap_remove(i);
            retired.push(done.resource);
            p.free.push(PagingFence { fence: done.fence, value: done.value });
        } else {
            i += 1;
        }
    }
    PENDING.store(p.pending.len() as u64, Ordering::Release);
}

/// `ExecuteCommandLists` behind the paging still pending: every host
/// submission goes through here.
///
/// # Safety
/// As `ExecuteCommandLists`: closed lists of this queue's type, whose
/// resources live until the GPU is done with them.
pub(crate) unsafe fn execute(queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
    gate(queue);
    // SAFETY: the caller meets ExecuteCommandLists' requirements.
    unsafe { queue.ExecuteCommandLists(lists) };
}

/// Makes `queue` wait for every texture still being paged in that it has
/// not waited for yet. (A texture is published only after its enqueue, so
/// any list using it is submitted after it is pending here.)
fn gate(queue: &ID3D12CommandQueue) {
    if PENDING.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut retired = Vec::new();
    let key = queue.as_raw() as usize;
    let mut fallback = Vec::new();
    {
        let mut p = paging();
        prune(&mut p, &mut retired);
        for e in &mut p.pending {
            if e.waited.contains(&key) {
                continue;
            }
            // SAFETY: a live queue and a fence of ours.
            match unsafe { queue.Wait(&e.fence, e.value) } {
                Ok(()) => {
                    e.waited.push(key);
                    COUNTS[3].fetch_add(1, Ordering::Relaxed);
                }
                Err(err) => {
                    // Never submit what may read memory still being paged in.
                    fallback.push((e.fence.clone(), e.value));
                    static SAID: AtomicBool = AtomicBool::new(false);
                    if !SAID.swap(true, Ordering::Relaxed) {
                        tracing::warn!(error = %err, "residency: a queue could not wait for a texture's paging; waited on the CPU (said once)");
                    }
                }
            }
        }
    }
    for (fence, value) in fallback {
        wait_for(&fence, value);
    }
}

/// Before a view of `resource` is written where a list already sent may
/// read it: waits until the texture is resident, if it is still pending.
pub(crate) fn settle(resource: &ID3D12Resource) {
    if PENDING.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut retired = Vec::new();
    let key = resource.as_raw();
    let wait = {
        let mut p = paging();
        prune(&mut p, &mut retired);
        p.pending.iter().find(|e| e.resource.as_raw() == key).map(|e| (e.fence.clone(), e.value))
    };
    if let Some((fence, value)) = wait {
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
        let _zone = larp_tracy::zone!("residency: a view waits for its texture");
        wait_for(&fence, value);
    }
}

fn wait_for(fence: &ID3D12Fence, value: u64) {
    // SAFETY: a null event waits on this thread; where that is refused,
    // polls until the value or device removal (`u64::MAX`).
    unsafe {
        if fence.SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default()).is_err() {
            while fence.GetCompletedValue() < value {
                std::thread::yield_now();
            }
        }
    }
}

/// Textures made resident by the paging queue, enqueues refused, views that
/// waited, queue waits.
pub(crate) fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A texture made not resident and enqueued is pending until its fence
    /// passes; a queue submitting then waits for it once, and the entry
    /// goes once the paging is done.
    #[test]
    fn a_queue_waits_once_for_a_texture_being_paged_in() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a plain device creation; no adapter: the test returns.
        if unsafe { D3D12CreateDevice(None, windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            return;
        }
        let device = device.expect("a device");
        let Ok(paging_device) = device.cast::<ID3D12Device3>() else {
            return;
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation with our descriptions.
        unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut texture,
            )
        }
        .expect("a texture not resident");
        let texture = texture.expect("a texture");
        let queue: ID3D12CommandQueue =
            // SAFETY: a plain creation.
            unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()) }.expect("a queue");
        let before = counts();
        assert!(enqueue_with(&device, &paging_device, &texture));
        gate(&queue);
        gate(&queue);
        let after = counts();
        assert_eq!(after[0] - before[0], 1, "one texture paged");
        // The paging may already be done at the first submission (then no wait).
        assert!(after[3] - before[3] <= 1, "waited at most once per queue");
        settle(&texture);
        let mut retired = Vec::new();
        prune(&mut paging(), &mut retired);
        assert!(paging().pending.iter().all(|e| e.resource.as_raw() != texture.as_raw()), "resident: no longer pending");
    }
}
