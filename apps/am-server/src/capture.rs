//! Copies the log lines one console command writes, for its RCON reply.
//!
//! Console output goes to the `tracing` log as before; [`CaptureLayer`]
//! only also records events on the thread running [`capture`], while it
//! runs. The binary installs the layer next to its normal log output;
//! without it, RCON replies are empty but commands still run.

use std::cell::RefCell;
use std::fmt::Write;

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, Filter};

/// Most lines one reply keeps.
pub const MAX_LINES: usize = 2000;

thread_local! {
    static LINES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// Runs `f`, returning what it logged on this thread at INFO or above.
pub fn capture<R>(f: impl FnOnce() -> R) -> (R, Vec<String>) {
    let outer = LINES.with(|l| l.borrow_mut().replace(Vec::new()));
    let r = f();
    let lines = LINES.with(|l| std::mem::replace(&mut *l.borrow_mut(), outer));
    (r, lines.unwrap_or_default())
}

/// The layer that feeds [`capture`]. Add it to the subscriber; it records
/// INFO and above whatever the normal log filter is.
pub fn layer<S>() -> impl Layer<S>
where
    S: Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    CaptureLayer.with_filter(Active)
}

struct CaptureLayer;

/// Lets events through only at INFO and above. Never `Interest::never`
/// for those, so callsites stay live for when a capture starts.
struct Active;

impl<S> Filter<S> for Active {
    fn enabled(&self, meta: &tracing::Metadata<'_>, _: &Context<'_, S>) -> bool {
        *meta.level() <= Level::INFO && LINES.with(|l| l.try_borrow().is_ok_and(|l| l.is_some()))
    }

    fn callsite_enabled(
        &self,
        meta: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        if *meta.level() <= Level::INFO {
            tracing::subscriber::Interest::sometimes()
        } else {
            tracing::subscriber::Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::INFO)
    }
}

impl<S: Subscriber> Layer<S> for CaptureLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut line = String::new();
        match *event.metadata().level() {
            Level::ERROR => line.push_str("error: "),
            Level::WARN => line.push_str("warning: "),
            _ => {}
        }
        let mut v = Fields::default();
        event.record(&mut v);
        line.push_str(&v.message);
        line.push_str(&v.rest);
        LINES.with(|l| {
            if let Ok(mut l) = l.try_borrow_mut()
                && let Some(lines) = l.as_mut()
                && lines.len() < MAX_LINES
            {
                lines.extend(line.lines().map(str::to_owned));
            }
        });
    }
}

/// `message key=value key=value`.
#[derive(Default)]
struct Fields {
    message: String,
    rest: String,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.rest, " {}={value:?}", field.name());
        }
    }
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn captures_only_inside_and_keeps_fields() {
        let sub = tracing_subscriber::registry().with(super::layer());
        tracing::subscriber::with_default(sub, || {
            tracing::info!("before");
            let ((), lines) = super::capture(|| {
                tracing::info!("hello {}", 1);
                tracing::warn!(resource = "x", "cannot start");
                tracing::debug!("too quiet");
            });
            assert_eq!(lines, ["hello 1", "warning: cannot start resource=x"]);
            let ((), none) = super::capture(|| {});
            assert!(none.is_empty());
        });
    }
}
