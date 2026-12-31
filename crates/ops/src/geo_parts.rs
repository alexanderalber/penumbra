//! Parts of a model picked by name: the `parts` param of `geo.assign_material` and `geo.transform`,
//! and `geo.delete`.
//!
//! What a pattern picks becomes a model of its own ([`Model::split`]) that draws from the same
//! buffers. A node keeps the pieces it made as long as the model and the pattern stay, so a part that
//! moves is the same piece in every frame and nothing downstream sees a new model.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use penumbra_core::{Error, ParamSpec};
use penumbra_gpu::Geo;
use penumbra_gpu::geo::{Item, Model, Removed};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};

use crate::chan::glob;
use crate::{gpu, waiting};

/// How many names a warning lists at most.
const NAMED: usize = 6;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "geo.delete",
            "Removes parts of a model by name. Hide the roof of a house, or keep only its windows.",
        )
        .param(ParamSpec::text("parts", "").doc(
            "The parts to remove: names separated by spaces. `*` matches any run of characters: `roof door*`. \
             `^name` keeps a part: `^window*` removes everything but the windows. The `parts` output of \
             geo.file lists the names",
        ))
        .input("in", DataKind::Geo)
        .output("out", DataKind::Geo)
        .describe_output("out", "The geometry without these parts. All other parts keep their ids, also those a geo.merge adds after them"),
        || Box::new(Delete::default()) as Box<dyn Operator>,
    ))
}

/// The `parts` param of a node that works on parts: what it does to them, and what else to know.
pub(crate) fn parts_param(what: &str, note: &str) -> ParamSpec {
    ParamSpec::text("parts", "*").doc(&format!(
        "{what}: names separated by spaces. `*` matches any run of characters: `window* door`. `^name` \
         leaves a part out. {note} The `parts` output of geo.file lists the names"
    ))
}

/// Whether `pattern` means the geometry as a whole.
pub(crate) fn is_all(pattern: &str) -> bool {
    pattern.trim() == "*"
}

/// The words of a pattern.
#[derive(Default, PartialEq)]
struct Pattern {
    /// Each with whether it leaves parts out.
    words: Vec<(String, bool)>,
}

impl Pattern {
    fn new(text: &str) -> Self {
        let word = |w: &str| match w.strip_prefix('^') {
            Some(w) => (w.to_string(), true),
            None => (w.to_string(), false),
        };
        Self { words: text.split_whitespace().map(word).collect() }
    }

    /// Whether the pattern picks a part called `name`, and which words match it. With nothing but
    /// words that leave out, every other part is picked.
    fn picks(&self, name: &str) -> (bool, Vec<bool>) {
        let hits: Vec<bool> = self.words.iter().map(|(w, _)| glob(w, name)).collect();
        let hit = |out: bool| self.words.iter().zip(&hits).any(|((_, o), h)| *o == out && *h);
        let only_out = !self.words.is_empty() && self.words.iter().all(|(_, out)| *out);
        ((only_out || hit(false)) && !hit(true), hits)
    }
}

/// A model in pieces.
pub(crate) struct Split {
    /// The parts that were not picked, all together.
    pub(crate) rest: Option<Arc<Model>>,
    /// The parts that were: one piece, or one for each.
    pub(crate) picked: Vec<Arc<Model>>,
    /// Per word of the pattern, whether it matches a part.
    hits: Vec<bool>,
}

/// The pieces a node made of its input's models, by the models' ids.
#[derive(Default)]
pub(crate) struct Pieces {
    pattern: Pattern,
    made: HashMap<u64, Arc<Split>>,
}

impl Pieces {
    /// GPU memory of the pieces beyond the models they were made from: finer copies for height maps.
    pub(crate) fn gpu_bytes(&self) -> u64 {
        // A model whose parts stay together is no piece made here.
        let made = |(id, s): (&u64, &Arc<Split>)| {
            let pieces = s.rest.iter().chain(&s.picked).filter(|m| m.id != *id);
            pieces.map(|m| m.bytes()).sum::<u64>()
        };
        self.made.iter().map(made).sum()
    }

    /// Splits the model of each item of `input` by the pattern `text`, with `each` picked part on its
    /// own. `None` where no word of the pattern matches: then the node changes nothing, whatever it
    /// does. Warns about words without a match.
    pub(crate) fn split(
        &mut self,
        cx: &CookContext<'_>,
        input: &Geo,
        text: &str,
        each: bool,
    ) -> Option<Vec<Arc<Split>>> {
        let pattern = Pattern::new(text);
        if pattern != self.pattern {
            *self = Self { pattern, made: HashMap::new() };
        }
        let mut before = std::mem::take(&mut self.made);
        let mut splits = Vec::with_capacity(input.items.len());
        for item in &input.items {
            let split = self.made.entry(item.model.id).or_insert_with(|| {
                before
                    .remove(&item.model.id)
                    .unwrap_or_else(|| Arc::new(split(&item.model, &self.pattern, each)))
            });
            splits.push(split.clone());
        }
        let hit = |k: usize| self.made.values().any(|s| s.hits.get(k) == Some(&true));
        let (found, lost): (Vec<_>, Vec<_>) =
            self.pattern.words.iter().enumerate().partition(|(k, _)| hit(*k));
        if !lost.is_empty() && !input.items.is_empty() {
            let words: Vec<String> = lost.iter().map(|(_, (w, _))| format!("`{w}`")).collect();
            cx.warn(format!("no part is called {}. The parts here: {}", words.join(" or "), names(input)));
        }
        (!found.is_empty()).then_some(splits)
    }
}

fn split(model: &Arc<Model>, pattern: &Pattern, each: bool) -> Split {
    let mut hits = vec![false; pattern.words.len()];
    let mut picked: BTreeMap<u32, bool> = BTreeMap::new();
    for id in model.part_ids() {
        picked.entry(id).or_insert_with(|| {
            let (picks, words) = pattern.picks(model.parts().get(id as usize).map_or("", String::as_str));
            hits.iter_mut().zip(words).for_each(|(h, w)| *h |= w);
            picks
        });
    }
    // 0 the rest, from 1 what is picked.
    let mut pieces = model.split(|id| match picked.get(&id) {
        Some(true) if each => id.saturating_add(1),
        Some(true) => 1,
        _ => 0,
    });
    Split { rest: pieces.remove(&0), picked: pieces.into_values().collect(), hits }
}

/// The first names of the parts `geo` shows, for a warning.
fn names(geo: &Geo) -> String {
    let (mut seen, mut models, mut first) = (HashSet::new(), HashSet::new(), Vec::new());
    for model in geo.items.iter().map(|i| &i.model).filter(|m| models.insert(m.id)) {
        for name in model.part_ids().filter_map(|id| model.parts().get(id as usize)) {
            if seen.insert(name.as_str()) && first.len() < NAMED {
                first.push(name.as_str());
            }
        }
    }
    let more = seen.len() - first.len();
    let list = first.join(", ");
    if more > 0 { format!("{list} and {more} more") } else { list }
}

#[derive(Default)]
struct Delete {
    pieces: Pieces,
}

impl Operator for Delete {
    fn gpu_bytes(&self) -> u64 {
        self.pieces.gpu_bytes()
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let Some(input) = cx.input_as::<Geo>(0) else { return Err(waiting(cx)) };
        gpu(cx)?;
        let Some(splits) = self.pieces.split(cx, input, cx.text("parts")?, false) else {
            let geo = Geo { preview: None, ..input.clone() };
            return Ok(Cooked::Outputs(vec![Data::new(DataKind::Geo, geo)]));
        };
        let (mut items, mut removed) = (Vec::with_capacity(input.items.len()), input.removed.clone());
        // Pieces of one model have one list of names: it is kept once.
        let mut kept = HashSet::new();
        for (item, split) in input.items.iter().zip(&splits) {
            match &split.rest {
                Some(model) => items.push(Item { model: model.clone(), ..item.clone() }),
                // Its ids stay taken, or those of whatever is merged after it would move.
                None => {
                    let parts = item.model.parts();
                    if kept.insert((item.part_offset, Arc::as_ptr(parts))) {
                        removed.push(Removed { part_offset: item.part_offset, parts: parts.clone() });
                    }
                }
            }
        }
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Geo, Geo { items, removed, preview: None })]))
    }
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    #[test]
    fn patterns_pick_parts() {
        let names = ["wall", "window_1", "window_2", "Front Door"];
        for (text, want) in [
            ("*", vec!["wall", "window_1", "window_2", "Front Door"]),
            ("window*", vec!["window_1", "window_2"]),
            ("window* ^window_2 wall", vec!["wall", "window_1"]),
            ("^window*", vec!["wall", "Front Door"]),
            ("Front*Door", vec!["Front Door"]),
            ("door", vec![]),
            ("", vec![]),
        ] {
            let p = Pattern::new(text);
            assert_eq!(names.iter().filter(|n| p.picks(n).0).copied().collect::<Vec<_>>(), want, "{text}");
        }
    }
}
