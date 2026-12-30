use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::PnexFlowError;
use crate::runtime::eval;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

/// A message with this array replaces the configured properties (editor button with a value, admin API).
const USER_INJECT_PROPS: &str = "__user_inject_props__";

#[derive(Debug, Clone, Deserialize)]
struct RedPropertyTriple {
    p: String,

    #[serde(default)]
    vt: RedPropertyType,

    #[serde(default)]
    v: String,
}

#[derive(serde::Deserialize, Debug)]
struct InjectNodeConfig {
    #[serde(default)]
    props: Vec<RedPropertyTriple>,

    #[serde(default, deserialize_with = "json::deser::str_to_option_f64")]
    repeat: Option<f64>,

    #[serde(default)]
    crontab: String,

    #[serde(default)]
    once: bool,

    #[serde(rename = "onceDelay", default)]
    once_delay: Option<f64>,
}

#[derive(Debug)]
#[flow_node("inject", red_name = "inject")]
struct InjectNode {
    base: BaseFlowNodeState,
    config: InjectNodeConfig,
}

/// A crontab with seconds. As in upstream, a day matches the day of the month or the day of the week.
fn parse_crontab(crontab: &str) -> Result<croner::Cron, croner::errors::CronError> {
    croner::parser::CronParser::builder().seconds(croner::parser::Seconds::Required).build().parse(crontab)
}

impl InjectNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        _config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let json = handle_legacy_json(&_config.rest);
        let mut inject_node_config = InjectNodeConfig::deserialize(&json)?;

        // fix the `crontab`
        if !inject_node_config.crontab.is_empty() {
            if inject_node_config.crontab.split_whitespace().count() == 6 {
                inject_node_config.crontab = inject_node_config.crontab.to_string();
            } else {
                inject_node_config.crontab = format!("0 {}", inject_node_config.crontab);
            }
        }

        let node = InjectNode { base: base_node, config: inject_node_config };
        Ok(Box::new(node))
    }

    async fn once_task(&self, stop_token: CancellationToken) -> crate::Result<()> {
        if let Some(once_delay_value) = self.config.once_delay {
            crate::utils::async_util::delay(Duration::from_secs_f64(once_delay_value), stop_token.clone()).await?;
        }

        self.trigger(stop_token).await?;
        Ok(())
    }

    /// Upstream runs the schedule in the time zone of the host.
    async fn cron_task(&self, stop_token: CancellationToken) -> crate::Result<()> {
        let cron = parse_crontab(&self.config.crontab)
            .map_err(|e| PnexFlowError::invalid_operation(&format!("Invalid cron '{}': {e}", self.config.crontab)))?;
        loop {
            let next = cron.find_next_occurrence(&chrono::Local::now(), false)?;
            // In steps: the clock of the host can change during the wait.
            while let Ok(left) = (next - chrono::Local::now()).to_std()
                && !left.is_zero()
            {
                crate::utils::async_util::delay(left.min(Duration::from_secs(30)), stop_token.clone()).await?;
            }
            if let Err(e) = self.trigger(stop_token.clone()).await {
                log::error!("Failed to inject: {e}");
            }
        }
    }

    async fn repeat_task(&self, repeat_interval: f64, stop_token: CancellationToken) -> crate::Result<()> {
        while !stop_token.is_cancelled() {
            crate::utils::async_util::delay(Duration::from_secs_f64(repeat_interval), stop_token.clone()).await?;
            self.trigger(stop_token.clone()).await?;
        }
        log::info!("The `repeat` task has been stopped.");
        Ok(())
    }

    /// Upstream `node.emit("input", {})`: a timer sends an empty message to the input handler.
    async fn trigger(&self, stop_token: CancellationToken) -> crate::Result<()> {
        FlowNodeBehavior::inject_msg(self, MsgHandle::new(Msg::default()), stop_token).await
    }

    /// Upstream input handler: set the properties on the message, then send it.
    async fn process(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        let mut errors = Vec::new();
        {
            let mut guard = msg.write().await;
            let user_props = guard.remove(USER_INJECT_PROPS);
            let props = match user_props {
                Some(props @ Variant::Array(_)) => {
                    Vec::<RedPropertyTriple>::deserialize(serde_json::to_value(&props)?)?
                }
                _ => self.config.props.clone(),
            };
            for prop in props.iter() {
                if prop.p.is_empty() || (prop.vt == RedPropertyType::Jsonata && prop.v.is_empty()) {
                    continue;
                }
                // Each property sees the ones set before it (`x+2` sees `x`).
                match eval::evaluate_raw_node_property(&prop.v, prop.vt, Some(self), self.flow().as_ref(), Some(&guard))
                    .await
                {
                    Ok(value) => guard.set_nav_stripped(&prop.p, value, true)?,
                    Err(e) if prop.vt == RedPropertyType::Jsonata => {
                        errors.push(format!("inject.errors.invalid-expr: {e}"))
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }
            if !guard.contains(wellknown::MSG_ID_PROPERTY) {
                guard.set(wellknown::MSG_ID_PROPERTY.to_string(), Variant::String(Msg::generate_id().to_string()));
            }
        }
        if !errors.is_empty() {
            return Err(PnexFlowError::InvalidOperation(errors.join("; ")).into());
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }

    async fn run_triggers(self: Arc<Self>, stop_token: CancellationToken) {
        let mut is_executed = false;
        if self.config.once {
            is_executed = true;
            if let Err(e) = self.once_task(stop_token.clone()).await {
                log::warn!("The 'once_task' failed: {e}");
            }
        }

        if let Some(repeat_interval) = self.config.repeat {
            is_executed = true;
            if let Err(e) = self.repeat_task(repeat_interval, stop_token.clone()).await {
                if let Some(pnex_flow_err) = e.downcast_ref::<PnexFlowError>() {
                    if matches!(pnex_flow_err, PnexFlowError::TaskCancelled) {
                        log::debug!("The 'repeat_task' was cancelled");
                    } else {
                        log::warn!("The 'repeat_task' failed: {e}");
                    }
                } else {
                    log::warn!("The 'repeat_task' failed: {e}");
                }
            }
        } else if !self.config.crontab.is_empty() {
            is_executed = true;
            if let Err(e) = self.clone().cron_task(stop_token.clone()).await {
                log::warn!("The CRON task failed: {e}");
            }
        }

        if !is_executed {
            log::debug!("The InjectNode(id='{}', name='{}') has no trigger.", self.id(), self.name());
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for InjectNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        let triggers = tokio::spawn(self.clone().run_triggers(stop_token.clone()));
        while !stop_token.is_cancelled() {
            let cancel = stop_token.clone();
            with_uow(self.as_ref(), stop_token.clone(), |node, msg| async move { node.process(msg, cancel).await })
                .await;
        }
        let _ = triggers.await;
    }
}

fn handle_legacy_json(orig: &Value) -> Value {
    let mut n = orig.clone();
    if let Value::Object(map) = &mut n {
        if let Some(props) = map.get_mut("props") {
            if let Value::Array(props_array) = props {
                for prop in props_array {
                    if let Value::Object(prop_map) = prop
                        && let Some(p) = prop_map.get("p")
                    {
                        if p == "payload" && !prop_map.contains_key("v") {
                            prop_map.insert("v".to_owned(), orig["payload"].clone());
                            prop_map.insert("vt".to_owned(), orig["payloadType"].clone());
                        } else if p == "topic"
                            && prop_map.get("vt") == Some(&Value::String("str".to_owned()))
                            && !prop_map.contains_key("v")
                        {
                            prop_map.insert("v".to_owned(), orig["topic"].clone());
                        }
                    }
                }
            }
        } else {
            let mut new_props = Vec::new();
            new_props.push(serde_json::json!({
                "p": "payload",
                "v": orig["payload"],
                "vt": orig["payloadType"]
            }));
            new_props.push(serde_json::json!({
                "p": "topic",
                "v": orig["topic"],
                "vt": "str"
            }));
            map.insert("props".to_owned(), Value::Array(new_props));
        }
    }
    n
}

mod inject_web {
    use super::*;
    use crate::runtime::model::json::deser::parse_red_id_str;
    use crate::runtime::nodes::CancellationToken;
    use crate::web::StaticWebHandler;
    use axum::extract::Path;
    use axum::{http::StatusCode, response::IntoResponse};
    // POST /inject/:id
    // Now accepts Extension<Arc<dyn WebStateCore>> for state access
    use crate::web::web_state_trait::WebStateCore;
    use axum::Extension;
    use std::sync::Arc;

    async fn inject_post_handler(
        Path(id_str): Path<String>,
        Extension(state): Extension<Arc<dyn WebStateCore + Send + Sync>>,
        body: axum::body::Bytes,
    ) -> axum::response::Response {
        // Extract node id from path
        if id_str.is_empty() {
            return StatusCode::BAD_REQUEST.into_response();
        }

        // Convert id_str to ElementId (hex string)
        let eid = match parse_red_id_str(id_str.as_str()) {
            Some(eid) => eid,
            None => return StatusCode::BAD_REQUEST.into_response(),
        };

        // Find the node by id via Engine from state
        let engine_guard = state.engine().read().await;
        let engine = match engine_guard.as_ref() {
            Some(engine) => engine.clone(),
            None => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        };
        let node = engine.find_flow_node_by_id(&eid);
        if let Some(node) = node {
            // Only allow inject nodes
            if node.type_str() != "inject" {
                return StatusCode::NOT_FOUND.into_response();
            }
            // Optionally check permissions here (not implemented)

            // Upstream `node.receive(req.body)` when the body has `__user_inject_props__`, else `node.receive()`.
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let msg = match body.get(USER_INJECT_PROPS) {
                Some(_) => match Msg::deserialize(body) {
                    Ok(msg) => msg,
                    Err(_) => return StatusCode::BAD_REQUEST.into_response(),
                },
                None => Msg::default(),
            };
            if node.inject_msg(MsgHandle::new(msg), CancellationToken::new()).await.is_err() {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            (StatusCode::OK, "OK").into_response()
        } else {
            StatusCode::NOT_FOUND.into_response()
        }
    }

    fn _inject_post_router() -> axum::routing::MethodRouter {
        axum::routing::post(inject_post_handler)
    }

    inventory::submit! {
        StaticWebHandler {
            type_: "/inject/{node_id_str}",
            // Handler is registered with Extension extractor for Arc<dyn WebStateCore>
            router: _inject_post_router,
            permission: "inject.write",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::engine::build_test_engine;
    use chrono::Timelike;
    use serde_json::json;
    use std::time::Duration;

    /// Whether this process is in the zone `tz`. If not, run the test again in a process that is:
    /// `TZ` is read once per process.
    fn in_zone(tz: &str, test: &str) -> bool {
        if std::env::var("TZ").as_deref() == Ok(tz) {
            return true;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg(format!("inject::tests::{test}"))
            .env("TZ", tz)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}");
        false
    }

    /// node-red#188. Windows does not read `TZ`, and a program in QEMU cannot start itself.
    #[cfg_attr(
        not(all(unix, any(target_arch = "x86_64", target_vendor = "apple"))),
        ignore = "needs TZ and a native process"
    )]
    #[test]
    fn a_crontab_follows_summer_time() {
        use chrono::TimeZone;
        if !in_zone("CET-1CEST,M3.5.0,M10.5.0/3", "a_crontab_follows_summer_time") {
            return;
        }
        let cron = parse_crontab("0 0 8 * * *").unwrap();
        for (month, day, utc_hour) in [(3, 27, 7), (3, 28, 6), (10, 23, 6), (10, 24, 7)] {
            let now = chrono::Local.with_ymd_and_hms(2026, month, day, 12, 0, 0).unwrap();
            let next = cron.find_next_occurrence(&now, false).unwrap();
            assert_eq!((next.hour(), next.to_utc().hour()), (8, utc_hour), "after {now}");
        }
    }

    /// Friday the 13th needs two fields that match: a crontab takes each Friday and each 13th.
    #[test]
    fn a_crontab_takes_the_day_of_the_month_or_of_the_week() {
        use chrono::{Datelike, TimeZone};
        let cron = parse_crontab("0 0 0 13 * 5").unwrap();
        let start = chrono::Utc.with_ymd_and_hms(2026, 10, 10, 0, 0, 0).unwrap();
        let days: Vec<_> = cron.iter_after(start).take(3).map(|d| d.day()).collect();
        assert_eq!(days, [13, 16, 23]);
    }

    /// Five hours away from UTC.
    #[cfg_attr(
        not(all(unix, any(target_arch = "x86_64", target_vendor = "apple"))),
        ignore = "needs TZ and a native process"
    )]
    #[tokio::test]
    async fn a_crontab_is_in_local_time() {
        if !in_zone("XYZ-5", "a_crontab_is_in_local_time") {
            return;
        }
        let hour = chrono::Local::now().hour();
        assert_ne!(hour, chrono::Utc::now().hour(), "the time zone is not in use");
        let flows = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "z": "100", "type": "inject", "props": [], "wires": [["2"]],
             "crontab": format!("* * {},{} * * *", hour, (hour + 1) % 24)},
            {"id": "2", "z": "100", "type": "test-once"}
        ]);
        let engine = build_test_engine(flows).unwrap();
        let msgs = engine.run_once_with_inject(1, Duration::from_secs(5), Vec::new()).await.unwrap();
        assert_eq!(msgs.len(), 1);
    }

    #[test]
    fn parse_red_property_triple_should_be_ok() {
        let data = r#"
        [{
            "p": "timestamp",
            "v": "",
            "vt": "date"
        }]
        "#;

        // Parse the string of data into serde_json::Value.
        let v: serde_json::Value = serde_json::from_str(data).unwrap();
        let triples = Vec::<RedPropertyTriple>::deserialize(&v).unwrap();
        assert_eq!(1, triples.len());
        assert_eq!("timestamp", triples[0].p);
        assert_eq!(RedPropertyType::Date, triples[0].vt);
    }
}
