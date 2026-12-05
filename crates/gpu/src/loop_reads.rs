//! Arrays a shader reads by a loop index, for a warning on the node that loads the shader.
//!
//! Direct3D's DXC compiler (the one the Windows package ships) makes a loop slow that reads
//! several `var<private>` or function-local arrays by an index only known at run time. Measured on
//! the raymarch example's `morph.wgsl` (RTX 3090 at 80 % power, 1920 x 1080), DXC against FXC:
//!
//! | arrays read by the shape number at every march step | reads | DXC ms | FXC ms |
//! |---|---|---|---|
//! | one mat3x3f, two vec3f, four of scalars | 9 | 13.4 | 2.7 |
//! | two vec3f, four of scalars | 6 | 4.9 | 2.1 |
//! | one vec3f, four of scalars | 5 | 3.3 | 2.1 |
//! | one mat3x3f, one vec3f | 4 | 6.8 | 3.2 |
//! | one vec3f, two of scalars | 3 | 2.4 | 2.3 |
//! | one vec3f (the colours, as shipped) | 1 | 2.5 | 2.3 |
//!
//! The size of an array did not matter: one array of 81 numbers (324 bytes) or of 81 vec4i
//! (1296 bytes), read in a double loop, cost the same under both compilers, private or local.
//!
//! So the rule counts the arrays a loop reads by a changing index, a matrix array as one read
//! per column, and flags a shader at [`FLAGGED_READS`] or more. Arrays in uniform, storage or
//! workgroup memory and reads by a constant index do not count. A read counts when it sits
//! inside a loop, or anywhere in a function some loop calls (directly or through other
//! functions). The count is over the whole shader, not per loop. The check runs once per
//! compile, on the module naga has already parsed and validated.

use naga::{Expression, Handle, Statement, TypeInner};

/// This many reads per index, or more, and the shader is flagged ([`LoopRead::reads`] summed).
/// Measured (module docs): 3 and fewer cost little, 4 and more 1.6 to 5 times FXC's time.
pub(crate) const FLAGGED_READS: u32 = 4;

/// One array a loop reads by a changing index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopRead {
    /// The variable's name in the source (the function argument's, for an array passed in).
    pub name: String,
    /// The line of the first such read, 1-based, in the source as given to the compile.
    pub line: usize,
    /// Reads one element takes: a matrix's columns, 1 for anything else.
    pub reads: u32,
}

/// The arrays in the private or function address space that `module` reads by a changing
/// index inside a loop, in order of their first read. Only reads in the first `user_len` bytes
/// of `full` (the source the module was parsed from) count: the user's file comes first there,
/// the prelude penumbra adds after it.
pub(crate) fn find(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    full: &str,
    user_len: usize,
) -> Vec<LoopRead> {
    let mut bodies: Vec<(Option<Handle<naga::Function>>, &naga::Function, &naga::valid::FunctionInfo)> =
        module.functions.iter().map(|(h, f)| (Some(h), f, &info[h])).collect();
    for (i, e) in module.entry_points.iter().enumerate() {
        bodies.push((None, &e.function, info.get_entry_point(i)));
    }

    // Which expressions each function evaluates inside a loop, and whom it calls from where.
    let walks: Vec<Walk> = bodies.iter().map(|(_, f, _)| Walk::of(f)).collect();

    // A function a loop calls runs every iteration: all of it counts, and so does whatever it
    // calls. Repeated until nothing new turns hot; the call graph has no cycles in WGSL.
    let mut hot: Vec<Handle<naga::Function>> = Vec::new();
    loop {
        let mut grew = false;
        for ((handle, _, _), walk) in bodies.iter().zip(&walks) {
            let caller_hot = handle.is_some_and(|h| hot.contains(&h));
            for (callee, in_loop) in &walk.calls {
                if (*in_loop || caller_hot) && !hot.contains(callee) {
                    hot.push(*callee);
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }

    let mut found: Vec<LoopRead> = Vec::new();
    let mut seen: Vec<(Root, u32)> = Vec::new();
    for ((handle, fun, finfo), walk) in bodies.iter().zip(&walks) {
        let whole = handle.is_some_and(|h| hot.contains(&h));
        let kinds = naga::proc::ExpressionKindTracker::from_arena(&fun.expressions);
        let reader = Reader { module, fun, finfo, kinds: &kinds };
        for (h, in_loop) in &walk.emitted {
            if !(*in_loop || whole) {
                continue;
            }
            let start = fun.expressions.get_span(*h).to_range().map_or(usize::MAX, |r| r.start);
            if start >= user_len {
                continue;
            }
            for (root, reads) in reader.reads(*h) {
                if seen.iter().any(|(r, _)| *r == root) {
                    continue;
                }
                let Some(name) = root.name(module, fun) else { continue };
                let line = full.get(..start).map_or(0, |s| s.matches('\n').count()) + 1;
                seen.push((root, reads));
                found.push(LoopRead { name, line, reads });
            }
        }
    }
    found
}

/// The warning for `reads`, or `None` when too few arrays are read to matter.
pub(crate) fn warning(reads: &[LoopRead]) -> Option<String> {
    if reads.iter().map(|r| r.reads).sum::<u32>() < FLAGGED_READS {
        return None;
    }
    let names: Vec<String> = reads.iter().map(|r| format!("`{}` (line {})", r.name, r.line)).collect();
    Some(format!(
        "Slow on Windows: a loop reads the arrays {} by a changing index. The DXC compiler of \
         Direct3D makes such a loop 1.6 to 5 times slower. Work each value out from the index \
         inside the loop instead.",
        names.join(", ")
    ))
}

/// The warning for `module`, parsed from `full` whose first `user_len` bytes are the user's.
pub(crate) fn check(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    full: &str,
    user_len: usize,
) -> Option<String> {
    warning(&find(module, info, full, user_len))
}

/// The variable an array read starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Root {
    Global(Handle<naga::GlobalVariable>),
    Local(*const naga::Function, Handle<naga::LocalVariable>),
    Argument(*const naga::Function, u32),
}

impl Root {
    fn name(&self, module: &naga::Module, fun: &naga::Function) -> Option<String> {
        match *self {
            Root::Global(h) => module.global_variables.try_get(h).ok()?.name.clone(),
            Root::Local(_, h) => fun.local_variables.try_get(h).ok()?.name.clone(),
            Root::Argument(_, i) => fun.arguments.get(i as usize)?.name.clone(),
        }
    }
}

/// What a function evaluates, and calls, inside a loop or outside.
struct Walk {
    emitted: Vec<(Handle<Expression>, bool)>,
    calls: Vec<(Handle<naga::Function>, bool)>,
}

impl Walk {
    fn of(fun: &naga::Function) -> Self {
        let mut walk = Walk { emitted: Vec::new(), calls: Vec::new() };
        walk.block(&fun.body, false);
        walk
    }

    fn block(&mut self, block: &naga::Block, in_loop: bool) {
        for statement in block.iter() {
            match statement {
                Statement::Emit(range) => self.emitted.extend(range.clone().map(|h| (h, in_loop))),
                Statement::Block(b) => self.block(b, in_loop),
                Statement::If { accept, reject, .. } => {
                    self.block(accept, in_loop);
                    self.block(reject, in_loop);
                }
                Statement::Switch { cases, .. } => {
                    for case in cases {
                        self.block(&case.body, in_loop);
                    }
                }
                Statement::Loop { body, continuing, .. } => {
                    self.block(body, true);
                    self.block(continuing, true);
                }
                Statement::Call { function, .. } => self.calls.push((*function, in_loop)),
                _ => {}
            }
        }
    }
}

/// Finds the array reads one expression makes.
struct Reader<'a> {
    module: &'a naga::Module,
    fun: &'a naga::Function,
    finfo: &'a naga::valid::FunctionInfo,
    kinds: &'a naga::proc::ExpressionKindTracker,
}

impl Reader<'_> {
    /// The arrays `h` reads by a changing index, with their sizes: a load through a pointer
    /// into such an array, or an index into an array value.
    fn reads(&self, h: Handle<Expression>) -> Vec<(Root, u32)> {
        let mut out = Vec::new();
        match self.fun.expressions.try_get(h) {
            Ok(Expression::Load { pointer }) => self.chain(*pointer, &mut out),
            Ok(Expression::Access { base, .. }) if !self.is_pointer(*base) => self.chain(h, &mut out),
            _ => {}
        }
        out
    }

    /// Walks the access chain ending in `h` down to its variable; every changing index into an
    /// array on the way is a read of that array.
    fn chain(&self, mut h: Handle<Expression>, out: &mut Vec<(Root, u32)>) {
        let mut arrays: Vec<u32> = Vec::new();
        // The chain is as long as the nesting of the types; the bound only guards a malformed module.
        for _ in 0..64 {
            let Ok(expr) = self.fun.expressions.try_get(h) else { return };
            match *expr {
                Expression::Access { base, index } => {
                    if !self.kinds.is_const_or_override(index)
                        && let Some(reads) = self.element_reads(base)
                    {
                        arrays.push(reads);
                    }
                    h = base;
                }
                Expression::AccessIndex { base, .. } => h = base,
                Expression::Load { pointer } => h = pointer,
                Expression::GlobalVariable(g) => {
                    let private = self
                        .module
                        .global_variables
                        .try_get(g)
                        .is_ok_and(|v| v.space == naga::AddressSpace::Private);
                    if private {
                        out.extend(arrays.iter().map(|b| (Root::Global(g), *b)));
                    }
                    return;
                }
                Expression::LocalVariable(l) => {
                    out.extend(arrays.iter().map(|b| (Root::Local(self.fun, l), *b)));
                    return;
                }
                Expression::FunctionArgument(i) => {
                    out.extend(arrays.iter().map(|b| (Root::Argument(self.fun, i), *b)));
                    return;
                }
                _ => return,
            }
        }
    }

    fn inner(&self, h: Handle<Expression>) -> Option<&TypeInner> {
        // The validator made one entry per expression of the function.
        (h.index() < self.fun.expressions.len()).then(|| self.finfo[h].ty.inner_with(&self.module.types))
    }

    fn is_pointer(&self, h: Handle<Expression>) -> bool {
        matches!(self.inner(h), Some(TypeInner::Pointer { .. } | TypeInner::ValuePointer { .. }))
    }

    /// Reads one element of the array `base` is or points at takes: a matrix's columns, 1 for
    /// anything else. `None` for what is no array of fixed size (a vector, a matrix, a runtime
    /// sized array, which lives in a storage buffer anyway).
    fn element_reads(&self, base: Handle<Expression>) -> Option<u32> {
        let inner = match self.inner(base)? {
            TypeInner::Pointer { base, .. } => &self.module.types.get_handle(*base).ok()?.inner,
            other => other,
        };
        let TypeInner::Array { base: element, size: naga::ArraySize::Constant(_), .. } = inner else {
            return None;
        };
        Some(match self.module.types.get_handle(*element).ok()?.inner {
            TypeInner::Matrix { columns, .. } => columns as u32,
            _ => 1,
        })
    }
}

#[cfg(test)]
#[path = "loop_reads_tests.rs"]
mod tests;
