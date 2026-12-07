use std::fmt;

use chrono::{SecondsFormat, Utc};
use serde_json::Value;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

pub fn configure() {
    let level = level_from(&std::env::var("LOG_LEVEL").unwrap_or_default());
    let filter = EnvFilter::new(format!("{level},sqlx::query=warn,aws=warn,hyper=warn"));
    tracing_subscriber::fmt()
        .event_format(RailwayJson)
        .with_env_filter(filter)
        .init();
}

fn level_from(value: &str) -> &'static str {
    match value.trim().to_lowercase().as_str() {
        "debug" => "debug",
        "warn" | "warning" => "warn",
        "error" => "error",
        _ => "info",
    }
}

struct RailwayJson;

#[derive(Default)]
struct Fields {
    message: String,
    attributes: Vec<(&'static str, Value)>,
}

impl Fields {
    fn add(&mut self, field: &Field, value: Value) {
        match field.name() {
            "message" => {
                self.message = match value {
                    Value::String(text) => text,
                    other => other.to_string(),
                }
            }
            name if name.starts_with("log.") => {}
            name => self.attributes.push((name, value)),
        }
    }

    fn line(&self, time: &str, level: &str) -> String {
        let quoted = |text: &str| Value::from(text).to_string();
        let mut line = format!(
            "{{\"time\":{},\"level\":{},\"message\":{}",
            quoted(time),
            quoted(level),
            quoted(&self.message)
        );
        for (name, value) in &self.attributes {
            line.push(',');
            line.push_str(&quoted(name));
            line.push(':');
            line.push_str(&value.to_string());
        }
        line.push('}');
        line
    }
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.add(field, Value::from(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.add(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.add(field, Value::from(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.add(field, Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.add(field, Value::from(value));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.add(field, Value::from(format!("{value:?}")));
    }
}

impl<S, N> FormatEvent<S, N> for RailwayJson
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        _: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let time = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
        let level = event.metadata().level().as_str().to_lowercase();
        writeln!(writer, "{}", fields.line(&time, &level))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_the_go_shape() {
        let fields = Fields {
            message: "Slow \"query\"".to_string(),
            attributes: vec![("count", Value::from(2)), ("error", Value::from("a\nb"))],
        };
        assert_eq!(
            fields.line("2026-01-02T03:04:05Z", "warn"),
            r#"{"time":"2026-01-02T03:04:05Z","level":"warn","message":"Slow \"query\"","count":2,"error":"a\nb"}"#
        );
    }

    #[test]
    fn unknown_levels_mean_info() {
        assert_eq!(level_from(" WARNING "), "warn");
        assert_eq!(level_from("loud"), "info");
    }
}
