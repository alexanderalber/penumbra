// One row of the stops table as eight numbers, for the planner. A column the table lacks reads as
// 0 here, and 0 means "not given". An empty cell and a word read as 0 too.
// @read position
// @read w float = 0
// @read h float = 0
// @read at float = 0
// @read beat float = 0
// @read act float = 0
// @write place vec4 = [0, 0, 0, 0]
// @write cue vec4 = [0, 0, 0, 0]
fn main() {
    place = vec4f(position.xy, w, h);
    cue = vec4f(at, beat, act, 1.0);
}
