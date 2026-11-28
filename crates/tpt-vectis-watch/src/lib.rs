// SPDX-License-Identifier: MIT OR Apache-2.0
//! Local development IPC (DESIGN.md section 15).
//!
//! Protocol: one JSON request per line, one JSON response per line, over TCP. Requests:
//! * `{"op":"status"}`: counters and the number of known adapters.
//! * `{"op":"adapters"}`: the known adapters.
//! * `{"op":"fault","fault":{...},"rollback_to":"id@version","shadow":false}`: a repair plan.
//!
//! Design limits:
//! * Loopback only. [`bind_loopback`] refuses any other address. There is no cloud, no account,
//!   and no telemetry.
//! * Sequential: one connection at a time. This is a development daemon, not a server.
//! * Transport: TCP on localhost, on every platform. Unix sockets and named pipes are not used yet.
//! * Read-only with respect to the project. It plans repairs and never applies them.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tpt_vectis_compat::{plan_repair, Adapter, Fault, RepairOptions};

/// Counters and the adapter set the daemon answers from.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ServerState {
    adapters: Vec<Adapter>,
    faults_received: u64,
    plans_returned: u64,
    errors: u64,
}

impl ServerState {
    /// New state with the given known adapters.
    pub fn new(adapters: Vec<Adapter>) -> Self {
        Self {
            adapters,
            ..Self::default()
        }
    }

    /// Faults received so far.
    pub fn faults_received(&self) -> u64 {
        self.faults_received
    }

    /// Plans returned so far.
    pub fn plans_returned(&self) -> u64 {
        self.plans_returned
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Status,
    Adapters,
    Fault {
        fault: Box<Fault>,
        #[serde(default)]
        rollback_to: Option<String>,
        #[serde(default)]
        shadow: bool,
    },
}

/// Answer one request line. Pure function, so it can be tested without sockets.
pub fn handle_line(state: &mut ServerState, line: &str) -> String {
    let response = match serde_json::from_str::<Request>(line) {
        Err(e) => {
            state.errors += 1;
            json!({"ok": false, "error": format!("bad request: {e}")})
        }
        Ok(Request::Status) => json!({
            "ok": true,
            "faults_received": state.faults_received,
            "plans_returned": state.plans_returned,
            "errors": state.errors,
            "adapters": state.adapters.len(),
        }),
        Ok(Request::Adapters) => json!({"ok": true, "adapters": state.adapters}),
        Ok(Request::Fault {
            fault,
            rollback_to,
            shadow,
        }) => {
            state.faults_received += 1;
            let options = RepairOptions {
                rollback_to,
                shadow,
            };
            match plan_repair(&fault, &state.adapters, &options) {
                Ok(plan) => {
                    state.plans_returned += 1;
                    json!({"ok": true, "plan": plan})
                }
                Err(e) => {
                    state.errors += 1;
                    json!({"ok": false, "error": e.to_string()})
                }
            }
        }
    };
    response.to_string()
}

/// Bind a listener. Refuses any address that is not loopback.
pub fn bind_loopback(addr: SocketAddr) -> io::Result<TcpListener> {
    if !addr.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "vectis serve only binds loopback addresses (127.0.0.1, ::1)",
        ));
    }
    TcpListener::bind(addr)
}

/// Serve connections one at a time. Stops after `max_connections`, if given.
pub fn serve(
    listener: &TcpListener,
    state: &mut ServerState,
    max_connections: Option<usize>,
) -> io::Result<()> {
    for (index, stream) in listener.incoming().enumerate() {
        // A failed connection must not stop the daemon.
        if let Ok(stream) = stream {
            let _ = handle_connection(stream, state);
        }
        if max_connections.is_some_and(|max| index + 1 >= max) {
            break;
        }
    }
    Ok(())
}

fn handle_connection(stream: TcpStream, state: &mut ServerState) -> io::Result<()> {
    let reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        writeln!(writer, "{}", handle_line(state, &line))?;
    }
    Ok(())
}

/// Poll `snapshot` every `interval` until it differs from `baseline`.
///
/// Returns `true` on a change, or `false` after `max_polls` polls with no change (`None` means
/// poll forever). The file-watch loop in `vectis watch` uses this. It takes a closure so that
/// the timing logic can be tested without a filesystem.
pub fn wait_for_change<T, F>(
    mut snapshot: F,
    baseline: &T,
    interval: Duration,
    max_polls: Option<u32>,
) -> bool
where
    T: PartialEq,
    F: FnMut() -> T,
{
    let mut polls = 0u32;
    loop {
        if max_polls.is_some_and(|max| polls >= max) {
            return false;
        }
        std::thread::sleep(interval);
        polls += 1;
        if snapshot() != *baseline {
            return true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn wait_for_change_detects_a_change_and_respects_the_poll_limit() {
        let mut calls = 0;
        let changed = wait_for_change(
            || {
                calls += 1;
                if calls >= 3 {
                    2
                } else {
                    1
                }
            },
            &1,
            Duration::from_millis(1),
            Some(10),
        );
        assert!(changed);
        assert_eq!(calls, 3);

        let never = wait_for_change(|| 1, &1, Duration::from_millis(1), Some(4));
        assert!(!never, "no change within the poll limit");
    }
    use std::io::{BufRead, BufReader, Write};
    use std::net::Ipv4Addr;

    fn adapter() -> Adapter {
        Adapter {
            id: "nova.physics.spring_joint.v1_to_v2".into(),
            driver: "nova.physics.spring_joint".into(),
            from_schema: "1".into(),
            to_schema: "2".into(),
            verified: true,
            shadow_tested: true,
        }
    }

    fn fault_line() -> String {
        json!({
            "op": "fault",
            "fault": {
                "kind": "driver_schema_mismatch",
                "component": "nova.physics.SpringJoint",
                "expected_schema": "2",
                "found_schema": "1",
                "driver": "nova.physics.spring_joint",
                "driver_version": "0.3.0",
                "nova_version": "0.4.1",
                "entity_sample": [1042],
                "trace_id": "trace_t"
            },
            "rollback_to": "nova.physics.spring_joint@0.2.0"
        })
        .to_string()
    }

    #[test]
    fn fault_request_gets_the_spec_plan_and_counts() {
        let mut state = ServerState::new(vec![adapter()]);
        let resp: Value = serde_json::from_str(&handle_line(&mut state, &fault_line())).unwrap();
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["plan"]["repair_level"], 1);
        assert_eq!(resp["plan"]["hot_swap_allowed"], true);
        assert_eq!(state.faults_received(), 1);
        assert_eq!(state.plans_returned(), 1);
    }

    #[test]
    fn fault_without_rollback_is_an_error_response_not_a_plan() {
        let mut state = ServerState::new(vec![adapter()]);
        let line = fault_line().replace(",\"rollback_to\":\"nova.physics.spring_joint@0.2.0\"", "");
        let resp: Value = serde_json::from_str(&handle_line(&mut state, &line)).unwrap();
        assert_eq!(resp["ok"], false);
        assert!(resp["error"].as_str().unwrap().contains("rollback"));
        assert_eq!(state.plans_returned(), 0);
    }

    #[test]
    fn status_and_adapters_and_bad_input() {
        let mut state = ServerState::new(vec![adapter()]);
        let status: Value =
            serde_json::from_str(&handle_line(&mut state, r#"{"op":"status"}"#)).unwrap();
        assert_eq!(status["adapters"], 1);
        let adapters: Value =
            serde_json::from_str(&handle_line(&mut state, r#"{"op":"adapters"}"#)).unwrap();
        assert_eq!(
            adapters["adapters"][0]["id"],
            "nova.physics.spring_joint.v1_to_v2"
        );
        let bad: Value =
            serde_json::from_str(&handle_line(&mut state, r#"{"op":"reboot"}"#)).unwrap();
        assert_eq!(bad["ok"], false);
        assert_eq!(state.errors, 1);
    }

    #[test]
    fn non_loopback_bind_is_refused() {
        let addr = SocketAddr::from((Ipv4Addr::new(0, 0, 0, 0), 0));
        assert!(bind_loopback(addr).is_err());
        let public = SocketAddr::from((Ipv4Addr::new(192, 168, 1, 10), 0));
        assert!(bind_loopback(public).is_err());
    }

    #[test]
    fn tcp_round_trip_over_localhost() {
        let listener = bind_loopback(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut state = ServerState::new(vec![adapter()]);
            serve(&listener, &mut state, Some(1)).unwrap();
            state
        });

        let mut client = TcpStream::connect(addr).unwrap();
        writeln!(client, "{}", fault_line()).unwrap();
        writeln!(client, r#"{{"op":"status"}}"#).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let lines: Vec<String> = BufReader::new(client).lines().map(|l| l.unwrap()).collect();
        assert_eq!(lines.len(), 2);
        let plan: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(plan["plan"]["action"], "load_adapter_driver");
        let status: Value = serde_json::from_str(&lines[1]).unwrap();
        assert_eq!(status["faults_received"], 1);

        let state = server.join().unwrap();
        assert_eq!(state.plans_returned(), 1);
    }
}
