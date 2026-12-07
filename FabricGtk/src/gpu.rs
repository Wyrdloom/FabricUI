//! `Gpu`: the wgpu instance, adapter, device and queue areas draw with. An area presents its frames
//! on a surface of its own (`present`), which only the instance that made its device can make, so
//! the four are kept together; the areas of one thread share one (`Gpu::shared`).

use fabric_ui::OffscreenError;
use std::cell::RefCell;
use std::future::Future;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::task::{Poll, Wake, Waker};

/// A GPU to draw with: the instance that found the adapter, the adapter, and its device and queue.
/// Cheap to clone: clones are the same GPU.
#[derive(Clone, Debug)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

thread_local! {
    /// The GPU this thread's areas share, once one was asked for. Never dropped: wgpu can't let
    /// a device go while the thread's own storage is going, as it is when it ends.
    static SHARED: RefCell<Option<ManuallyDrop<Gpu>>> = const { RefCell::new(None) };
}

impl Gpu {
    /// A GPU of its own, on the default adapter. Fails where there is none.
    pub fn new() -> Result<Gpu, OffscreenError> {
        let instance = wgpu::Instance::default();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| OffscreenError::NoAdapter(e.to_string()))?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("FabricGtk"), ..Default::default() })).map_err(|e| OffscreenError::NoDevice(e.to_string()))?;
        Ok(Gpu { instance, adapter, device, queue })
    }

    /// The GPU this thread's areas share (`FabricArea::new`), made the first time it's asked for.
    pub fn shared() -> Result<Gpu, OffscreenError> {
        SHARED.with(|shared| {
            if let Some(gpu) = shared.borrow().as_ref() {
                return Ok(Gpu::clone(gpu));
            }
            let gpu = Gpu::new()?;
            *shared.borrow_mut() = Some(ManuallyDrop::new(gpu.clone()));
            Ok(gpu)
        })
    }
}

/// Wakes the thread waiting in `block_on`.
struct ThreadWaker(std::thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs one of wgpu's native futures, which are ready at once or soon, to its end on this thread.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}
