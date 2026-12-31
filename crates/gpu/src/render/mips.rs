//! Mip chains for the textures a render samples: the surfaces' textures and the projector
//! pictures. Without them a texture much larger than it appears gives one texel per pixel, so
//! fine detail turns into stairs along its edges and shimmers when anything moves. The textures
//! flowing between nodes have a single level and are rendered into again from frame to frame,
//! so each render copies the ones it uses into chains of its own and halves them level by
//! level, every time. The chains of one render are kept for the next, by size.
//!
//! A material's map that holds numbers (a normal, a roughness) counts by its file's own values: the
//! chain of a picture decoded from sRGB then starts with the decoding undone ([`Sampled::own`]).

use crate::{FORMAT, Gpu, Tex};

/// The pipeline that halves a level, and what it samples with.
pub(super) struct MipPipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// Writes a first level with the decoding from sRGB undone.
    own: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

impl MipPipeline {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render mips"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render mips"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../mips.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render mips"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("render mips"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (pipeline, own) = (pipeline("fs"), pipeline("fs_own"));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("render mips"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { layout, pipeline, own, sampler }
    }

    /// Draws `target` from `src` with `pipeline`.
    fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        src: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render mips"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render mips"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(pipeline);
        rp.set_bind_group(0, &group, &[]);
        rp.draw(0..3, 0..1);
    }
}

/// A texture as a render samples it.
#[derive(Clone)]
pub(super) struct Sampled {
    pub(super) tex: Tex,
    /// Its file's own values, for a picture decoded from sRGB that holds numbers.
    pub(super) own: bool,
}

impl Sampled {
    /// `tex` as it is.
    pub(super) fn plain(tex: Tex) -> Self {
        Self { tex, own: false }
    }

    /// `tex` as numbers: the decoding undone where it carries the mark of it.
    pub(super) fn numbers(tex: Tex) -> Self {
        let own = tex.is_from_srgb();
        Self { tex, own }
    }

    pub(super) fn same(&self, other: &Sampled) -> bool {
        self.own == other.own && self.tex.same(&other.tex)
    }
}

/// Levels down to one texel along the longer side.
pub(super) fn levels(size: (u32, u32)) -> u32 {
    32 - size.0.max(size.1).max(1).leading_zeros()
}

/// One texture's chain: all levels for sampling, and each level alone to draw into.
struct Chain {
    size: (u32, u32),
    texture: wgpu::Texture,
    all: wgpu::TextureView,
    each: Vec<wgpu::TextureView>,
}

impl Chain {
    fn new(gpu: &Gpu, size: (u32, u32)) -> Self {
        let count = levels(size);
        let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("render mips"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let all = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let each = (0..count)
            .map(|k| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: k,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        Self { size, texture, all, each }
    }
}

/// The chains a renderer keeps between renders.
#[derive(Default)]
pub(super) struct Mips {
    chains: Vec<Chain>,
}

/// One render's textures, each with the view the render samples it through.
pub(super) struct Mipped {
    views: Vec<(Sampled, wgpu::TextureView)>,
}

impl Mipped {
    /// The view to sample `t` through, as a [`Sampled`] with `own`: its chain, or itself where it
    /// has none (a single texel).
    pub(super) fn view<'a>(&'a self, t: &'a Tex, own: bool) -> &'a wgpu::TextureView {
        self.views.iter().find(|(x, _)| x.own == own && x.tex.same(t)).map_or(t.view(), |(_, v)| v)
    }
}

impl Mips {
    /// Bytes on the GPU of the chains kept.
    pub(super) fn bytes(&self) -> u64 {
        self.chains.iter().map(|c| crate::tex::texture_bytes(&c.texture)).sum()
    }

    /// Chains for `textures` (each once, however often it is named), encoded into `encoder`:
    /// the texture's texels, then each level from the one above. Chains of the last render are
    /// taken again where the size fits; those left over are dropped.
    pub(super) fn update(
        &mut self,
        gpu: &Gpu,
        pipe: &MipPipeline,
        encoder: &mut wgpu::CommandEncoder,
        textures: impl IntoIterator<Item = Sampled>,
    ) -> Mipped {
        let device = gpu.device();
        let mut old = std::mem::take(&mut self.chains);
        let mut views: Vec<(Sampled, wgpu::TextureView)> = Vec::new();
        for t in textures {
            let size = t.tex.size();
            if (levels(size) < 2 && !t.own) || views.iter().any(|(x, _)| x.same(&t)) {
                continue;
            }
            let chain = match old.iter().position(|c| c.size == size) {
                Some(k) => old.swap_remove(k),
                None => Chain::new(gpu, size),
            };
            // A picture of 32-bit floats goes into the chain of half floats through a pass.
            let half = match gpu.to_half(&t.tex) {
                Ok(h) => h,
                Err(e) => {
                    log::warn!("mip chain: {e}");
                    continue;
                }
            };
            if let (true, Some(first)) = (t.own, chain.each.first()) {
                pipe.draw(device, encoder, &pipe.own, half.view(), first);
            } else {
                encoder.copy_texture_to_texture(
                    half.texture().as_image_copy(),
                    chain.texture.as_image_copy(),
                    wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                );
            }
            for pair in chain.each.windows(2) {
                let [above, level] = pair else { continue };
                pipe.draw(device, encoder, &pipe.pipeline, above, level);
            }
            views.push((t, chain.all.clone()));
            self.chains.push(chain);
        }
        Mipped { views }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_reach_one_texel() {
        assert_eq!(levels((1, 1)), 1);
        assert_eq!(levels((2, 1)), 2);
        assert_eq!(levels((600, 840)), 10);
        assert_eq!(levels((1024, 16)), 11);
        assert_eq!(levels((0, 0)), 1);
    }
}
