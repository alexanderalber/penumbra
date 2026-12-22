//! Room for the editor's geometry, taken once at the start.
//!
//! egui-wgpu draws every window from one vertex and one index buffer. They start at a few
//! kilobytes and are replaced by larger ones whenever a frame does not fit. It panics when a
//! new buffer is refused, and near the limit of the video memory every new buffer is (see
//! `penumbra_gpu::vram`), however small: opening a panel would end the app. [`reserve`] makes
//! both large before anything else takes memory. They never shrink and are never remade while
//! frames fit.

use egui::epaint::{ClippedPrimitive, Mesh, Primitive, Vertex};
use egui_wgpu::{RenderState, ScreenDescriptor};

/// Bytes reserved in each of the two buffers. The editor at 3840 x 2160 with a large network open
/// needs little more than 1 MiB.
const RESERVED: usize = 16 << 20;

/// Makes both buffers of `render` large. Not on a software adapter, which has no video memory to
/// run out of and takes seconds for the upload.
pub fn reserve(render: &RenderState) {
    if render.adapter.get_info().device_type != wgpu::DeviceType::Cpu {
        upload(render, RESERVED);
    }
}

/// Hands egui-wgpu a mesh of `bytes` of vertices and as many of indices, which is uploaded and
/// never drawn: it has no other call that makes its buffers larger.
fn upload(render: &RenderState, bytes: usize) {
    let blank = Vertex { pos: egui::Pos2::ZERO, uv: egui::Pos2::ZERO, color: egui::Color32::TRANSPARENT };
    let mesh = Mesh {
        indices: vec![0; bytes / size_of::<u32>()],
        vertices: vec![blank; bytes / size_of::<Vertex>()],
        ..Default::default()
    };
    let job = ClippedPrimitive { clip_rect: egui::Rect::ZERO, primitive: Primitive::Mesh(mesh) };
    let screen = ScreenDescriptor { size_in_pixels: [1, 1], pixels_per_point: 1.0 };
    // Only paint callbacks record into it, and there are none.
    let mut encoder = render.device.create_command_encoder(&Default::default());
    render.renderer.write().update_buffers(&render.device, &render.queue, &mut encoder, &[job], &screen);
    // Sends the upload off, so its staging memory is free again before the first frame.
    render.queue.submit([]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// The largest buffer the test's device makes. Small, since a software adapter copies slowly.
    const LIMIT: usize = 1 << 20;

    /// Draws frames that grow up to nearly [`LIMIT`], on a device that refuses every buffer above
    /// it, and says whether egui-wgpu panicked. The refusal takes the same way as one for lack of
    /// memory: an error to the handler, and a buffer that cannot be written.
    fn growing_frames_panic(reserved: bool) -> bool {
        let render = crate::headless::software_render_state(|limits| limits.max_buffer_size = LIMIT as u64);
        let gpu = penumbra_gpu::Gpu::new(render.adapter.clone(), render.device.clone(), render.queue.clone());
        if reserved {
            upload(&render, LIMIT);
        }
        assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
        let panicked = [2, 6, 9]
            .into_iter()
            .any(|tenths| catch_unwind(AssertUnwindSafe(|| upload(&render, LIMIT * tenths / 10))).is_err());
        assert_eq!(gpu.errors().count > 0, panicked, "{:?}", gpu.errors());
        panicked
    }

    #[test]
    fn a_growing_frame_needs_no_new_buffer() {
        let _guard = crate::headless::software_run();
        assert!(growing_frames_panic(false), "egui-wgpu survives a refused buffer now: `reserve` can go");
        assert!(!growing_frames_panic(true));
    }
}
