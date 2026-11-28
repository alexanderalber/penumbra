
// The built-in materials: no program, so both hooks are stubs and the branches on PN_PROGRAM fold
// away. A material program puts its own code and the same stubs for the hooks it leaves out
// (render/program.rs).
const PN_PROGRAM: bool = false;
fn pn_vertex(v: PnModelVertex) -> PnModelVertex { return v; }
fn pn_surface(s: PnSurfaceIn) -> PnSurface { return pn_material(s); }
