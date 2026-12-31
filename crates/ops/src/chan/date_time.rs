//! `chan.date_time`: the computer's date and time of day.
//!
//! It follows the wall clock, also while the show stands still or runs at another speed, and hands
//! out new values only when the second changes, so what is wired to it rests in between.

use penumbra_core::{Channel, Chans, Error, Name};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};
use penumbra_system::local_time::{self, LocalTime};

use super::out;

/// Where the node takes the time from. A resource of the cooker that stands in for the system's
/// clock, such as a fixed time in a test.
#[derive(Clone, Copy)]
pub struct LocalClock(pub fn() -> Option<LocalTime>);

/// Registers `chan.date_time`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.date_time",
            "Gives the date and time of day from the computer's clock, so a piece can look different in the \
             evening or on a Sunday. To count seconds from a start, use chan.clock.",
        )
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "Local time, with daylight saving: `hour` (0 to 23), `minute`, `second`, `weekday` (1 for Monday \
             to 7 for Sunday), `day` (of the month, from 1), `month` (1 to 12), `year`, and `hours`: the time \
             of day as one number from 0 to 24, 21.5 at half past nine in the evening. They change once a \
             second, also while the show is paused",
        )
        .time_dependent(),
        || Box::new(DateTime::default()) as Box<dyn Operator>,
    ))
}

#[derive(Default)]
struct DateTime {
    given: Option<LocalTime>,
}

impl Operator for DateTime {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        // Looks again in the next frame, also when the show clock stands still.
        cx.waker().wake();
        let clock = cx.resource::<LocalClock>().map_or(local_time::now as fn() -> _, |c| c.0);
        let Some(t) = clock() else {
            self.given = None;
            return Err(CookError::failed("this computer does not say what time it is"));
        };
        if self.given.replace(t) == Some(t) {
            return Ok(Cooked::Unchanged);
        }
        let hours = f64::from(t.hour) + f64::from(t.minute) / 60.0 + f64::from(t.second) / 3600.0;
        let channels = [
            ("hour", f64::from(t.hour)),
            ("minute", f64::from(t.minute)),
            ("second", f64::from(t.second)),
            ("weekday", f64::from(t.weekday)),
            ("day", f64::from(t.day)),
            ("month", f64::from(t.month)),
            ("year", f64::from(t.year)),
            ("hours", hours),
        ]
        .into_iter()
        .map(|(name, value)| Ok(Channel { name: Name::new(name)?, samples: vec![value] }))
        .collect::<Result<_, Error>>()?;
        out(Chans::new(cx.rate().as_f64(), channels)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{F, connect, create};
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SECOND: AtomicU32 = AtomicU32::new(0);

    fn evening() -> Option<LocalTime> {
        let second = SECOND.load(Ordering::Relaxed);
        // Past 59 the clock has nothing to say.
        (second < 60).then_some(LocalTime {
            year: 2026,
            month: 3,
            day: 29,
            weekday: 7,
            hour: 21,
            minute: 30,
            second,
        })
    }

    #[test]
    fn it_gives_the_time_and_moves_with_the_second_while_the_show_stands() {
        let mut f =
            F::new(&[create("/d", "chan.date_time"), create("/n", "chan.null"), connect("/d", "/n", 0)]);
        f.cooker.provide(LocalClock(evening));
        let c = f.chans("/n");
        let values: Vec<(&str, f64)> = c.channels().iter().map(|c| (c.name.as_str(), c.value())).collect();
        let want = [
            ("hour", 21.0),
            ("minute", 30.0),
            ("second", 0.0),
            ("weekday", 7.0),
            ("day", 29.0),
            ("month", 3.0),
            ("year", 2026.0),
            ("hours", 21.5),
        ];
        assert_eq!(values, want);
        // Frames within the second hand on nothing new.
        let id = f.net.resolve(&"/n".parse().unwrap()).unwrap();
        let cooks = |f: &F| f.cooker.status(id).unwrap().stats.cooks;
        let before = cooks(&f);
        for _ in 0..30 {
            f.clock.advance(1);
            f.chans("/n");
        }
        assert_eq!(cooks(&f), before);
        // The next second, without the show clock.
        SECOND.store(36, Ordering::Relaxed);
        assert!((f.chans("/n").value(Some("hours")).unwrap() - 21.51).abs() < 1e-9);
        // A clock that fails is an error, and the node recovers.
        SECOND.store(60, Ordering::Relaxed);
        let node = f.net.resolve(&"/d".parse().unwrap()).unwrap();
        f.cooker.cook(&f.net, f.clock.now(), &[node], &[]);
        assert!(f.cooker.status(node).unwrap().error.is_some());
        SECOND.store(1, Ordering::Relaxed);
        assert_eq!(f.chans("/d").value(Some("second")), Some(1.0));
    }
}
