//! `vol` nodes: volumes, grids of cells filling a box in space ([`penumbra_gpu::Medium`]). A
//! simulation makes one (`vol.smoke`, fed by `vol.emitter` and shaped by `vol.obstacle`), `tex.render_volume` draws it.

use penumbra_core::Error;
use penumbra_graph::{DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

pub(crate) mod emitter;
pub(crate) mod obstacle;
pub(crate) mod smoke;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    emitter::register(types)?;
    obstacle::register(types)?;
    smoke::register(types)?;
    types.register(FnNodeType::new(
        NodeDesc::new("vol.null", "Passes a volume through unchanged. Connect other nodes here so you can replace the source with one wire.")
            .input("in", DataKind::Vol)
            .output("out", DataKind::Vol),
        || Box::new(crate::Null) as Box<dyn Operator>,
    ))?;
    Ok(())
}
