//! Mip chains for the textures a render samples: the surfaces' textures and the projector
//! pictures. Without them a texture much larger than it appears gives one texel per pixel, so
//! fine detail turns into stairs along its edges and shimmers when anything moves. The textures
//! flowing between nodes have a single level, so the ones a render uses are copied into chains and
//! halved there level by level.
//!
//! **Kept until the picture changes.** All renderers of a [`Gpu`] share one set of [`Chains`]: a
//! picture that `/out`, a thumbnail and a material's preview show is halved once. A chain counts for
//! the number its texture's content had when it was made ([`Tex::content`]). A texture whose writes
//! cannot be seen has no number, and its chain is made anew in every render.
//!
//! A material's map that holds numbers (a normal, a roughness) counts by its file's own values: the
//! chain of a picture decoded from sRGB then starts with the decoding undone ([`Sampled::own`]).

use std::sync::{Arc, Mutex};

use penumbra_core::{Error, lock};

use crate::tex::TexKey;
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

    /// What a pass that draws from `src` binds.
    fn group(&self, device: &wgpu::Device, src: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render mips"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    /// Draws `target` with `pipeline` from what `group` binds.
    fn draw(
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
        target: &wgpu::TextureView,
    ) {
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
        rp.set_bind_group(0, group, &[]);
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

/// One texture's chain: all levels for sampling, each level alone to draw into, and for each level
/// after the first what binds the one above it.
struct Chain {
    size: (u32, u32),
    texture: wgpu::Texture,
    all: wgpu::TextureView,
    each: Vec<wgpu::TextureView>,
    above: Vec<wgpu::BindGroup>,
}

impl Chain {
    /// `Err` where the GPU refuses it, near the video memory limit.
    fn new(gpu: &Gpu, pipe: &MipPipeline, size: (u32, u32)) -> Result<Self, Error> {
        let count = levels(size);
        let (chain, error) = gpu.scoped(|| {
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
            let each: Vec<wgpu::TextureView> = (0..count)
                .map(|k| {
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        base_mip_level: k,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            let above =
                each.iter().take(count as usize - 1).map(|view| pipe.group(gpu.device(), view)).collect();
            Self { size, texture, all, each, above }
        });
        match error {
            Some(e) => Err(Error::new(format!("cannot create a mip chain: {e}"))),
            None => Ok(chain),
        }
    }

    /// Fills it from `half`, a picture of its size in half floats: its texels, or with `own` what
    /// `own` binds of it with the decoding from sRGB undone, then each level from the one above.
    fn fill(
        &self,
        pipe: &MipPipeline,
        encoder: &mut wgpu::CommandEncoder,
        half: &Tex,
        own: Option<&wgpu::BindGroup>,
    ) {
        if let (Some(group), Some(first)) = (own, self.each.first()) {
            MipPipeline::draw(encoder, &pipe.own, group, first);
        } else {
            encoder.copy_texture_to_texture(
                half.source().as_image_copy(),
                self.texture.as_image_copy(),
                wgpu::Extent3d { width: self.size.0, height: self.size.1, depth_or_array_layers: 1 },
            );
        }
        for (group, level) in self.above.iter().zip(self.each.iter().skip(1)) {
            MipPipeline::draw(encoder, &pipe.pipeline, group, level);
        }
    }
}

/// A chain kept for the next render, and what it was made from.
struct Kept {
    key: TexKey,
    own: bool,
    /// The number of the picture in the chain ([`Tex::content`]); `None` while it is being filled and
    /// where the picture has none.
    content: Option<u64>,
    chain: Arc<Chain>,
    /// The count of [`Gpu::poll`] at its last use.
    used: u64,
}

/// Polls after which a chain nobody used goes, about two seconds. Previews of materials are drawn
/// twice a second while their pictures move, so theirs stay.
const IDLE_POLLS: u64 = 120;

/// The mip chains of all renderers of a [`Gpu`].
#[derive(Default)]
pub(crate) struct Chains {
    kept: Mutex<Vec<Kept>>,
    /// Chains filled so far.
    #[cfg(test)]
    made: std::sync::atomic::AtomicU64,
}

/// One render's textures, each with the chain it samples. Holds the chains until the render is
/// submitted: a chain someone holds is not filled with something else.
pub(super) struct Mipped {
    chains: Vec<(Sampled, Arc<Chain>)>,
}

impl Mipped {
    /// The view to sample `t` through, as a [`Sampled`] with `own`: its chain, or itself where it
    /// has none (a single texel).
    pub(super) fn view<'a>(&'a self, t: &'a Tex, own: bool) -> &'a wgpu::TextureView {
        self.chains.iter().find(|(x, _)| x.own == own && x.tex.same(t)).map_or(t.sampled(), |(_, c)| &c.all)
    }
}

impl Chains {
    /// Bytes on the GPU of the chains kept.
    pub(super) fn bytes(&self) -> u64 {
        lock(&self.kept).iter().map(|k| crate::tex::texture_bytes(&k.chain.texture)).sum()
    }

    /// Lets every chain be filled again at its next use: work that was handed to the queue may have
    /// been lost, and passes that filled chains with it.
    pub(crate) fn doubt(&self) {
        lock(&self.kept).iter_mut().for_each(|k| k.content = None);
    }

    #[cfg(test)]
    pub(super) fn made(&self) -> u64 {
        self.made.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Lets go of the chains whose textures are gone and of those not used for [`IDLE_POLLS`];
    /// `polls` is the count now.
    pub(crate) fn sweep(&self, polls: u64) {
        lock(&self.kept).retain(|k| k.key.alive() && polls.saturating_sub(k.used) <= IDLE_POLLS);
    }

    /// Chains for `textures`, each once, however often it is named. Where the picture is not the one a
    /// chain was made from, the passes that fill it are recorded and go out before anything the caller
    /// records or submits after this.
    pub(super) fn of(
        &self,
        gpu: &Gpu,
        pipe: &MipPipeline,
        textures: impl IntoIterator<Item = Sampled>,
    ) -> Result<Mipped, Error> {
        let mut chains: Vec<(Sampled, Arc<Chain>)> = Vec::new();
        let mut fill: Vec<(Sampled, Option<u64>, Arc<Chain>)> = Vec::new();
        for t in textures {
            if (levels(t.tex.size()) < 2 && !t.own) || chains.iter().any(|(x, _)| x.same(&t)) {
                continue;
            }
            // Asked for before the passes that read the picture are recorded: a write in between
            // leaves a chain that counts as older than it is, and the next render makes it again.
            let content = t.tex.content();
            let (chain, filled) = self.take(gpu, pipe, &t, content)?;
            if !filled {
                fill.push((t.clone(), content, chain.clone()));
            }
            chains.push((t, chain));
        }
        if !fill.is_empty() {
            self.fill(gpu, pipe, fill)?;
        }
        Ok(Mipped { chains })
    }

    /// The chain for `t`, and whether it holds the picture numbered `content` already. If not, it is
    /// the caller's to fill.
    fn take(
        &self,
        gpu: &Gpu,
        pipe: &MipPipeline,
        t: &Sampled,
        content: Option<u64>,
    ) -> Result<(Arc<Chain>, bool), Error> {
        let used = gpu.inner.polls.load(std::sync::atomic::Ordering::Relaxed);
        let mut kept = lock(&self.kept);
        let at = kept.iter().position(|k| k.own == t.own && k.key.is(&t.tex));
        if let Some(k) = at.and_then(|i| kept.get_mut(i)) {
            k.used = used;
            if content.is_some() && k.content == content {
                return Ok((k.chain.clone(), true));
            }
            k.content = None;
            // Held by a render of another thread: that one goes on with the old picture.
            if Arc::strong_count(&k.chain) == 1 {
                return Ok((k.chain.clone(), false));
            }
        }
        // The chain of a picture that is gone serves again: a node may make a new texture every frame.
        let size = t.tex.size();
        let gone = kept
            .iter()
            .position(|k| !k.key.alive() && k.chain.size == size && Arc::strong_count(&k.chain) == 1);
        let chain = match gone {
            Some(i) => kept.swap_remove(i).chain,
            None => Arc::new(Chain::new(gpu, pipe, size)?),
        };
        // Pictures that are gone go here too, for whoever renders without polling.
        kept.retain(|k| k.key.alive() && !(k.own == t.own && k.key.is(&t.tex)));
        kept.push(Kept { key: t.tex.key(), own: t.own, content: None, chain: chain.clone(), used });
        Ok((chain, false))
    }

    /// Records the passes that fill the chains, and marks these filled.
    fn fill(
        &self,
        gpu: &Gpu,
        pipe: &MipPipeline,
        fill: Vec<(Sampled, Option<u64>, Arc<Chain>)>,
    ) -> Result<(), Error> {
        #[cfg(test)]
        self.made.fetch_add(fill.len() as u64, std::sync::atomic::Ordering::Relaxed);
        // A picture of other than half floats goes into the chain of half floats through a pass.
        let halves = fill.iter().map(|(t, ..)| gpu.to_half(&t.tex)).collect::<Result<Vec<Tex>, _>>()?;
        let error = gpu.record_commands(
            "render mips",
            |encoder| {
                for ((t, _, chain), half) in fill.iter().zip(&halves) {
                    let own = t.own.then(|| pipe.group(gpu.device(), half.sampled()));
                    chain.fill(pipe, encoder, half, own.as_ref());
                }
            },
            None,
        );
        if let Some(e) = error {
            return Err(Error::new(format!("cannot make the mip chains: {e}")));
        }
        let mut kept = lock(&self.kept);
        for (_, content, chain) in &fill {
            if let Some(k) = kept.iter_mut().find(|k| Arc::ptr_eq(&k.chain, chain)) {
                k.content = *content;
            }
        }
        Ok(())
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
