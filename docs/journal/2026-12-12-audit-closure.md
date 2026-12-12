# Audit closure, 2026-12-12

## 1. Summary

This record closes the findings A1 to A32 of `2026-12-10-audit.md`. Each finding has a status and its evidence:

- **fixed**: a commit before this closure fixed it.
- **fixed now**: a commit of this closure fixes it.
- **decision Dn**: the behaviour stays. The decision records why.

The closure also fixes the group restart of a partial deploy and the Node set names of the serial Plug-in. The test of the serial Nodes on a real device is a manual step (`compatibility.md` §7).

## 2. Findings

| Item | Status | Evidence |
|---|---|---|
| A1 | fixed | `887085d`: Basic, Digest and Bearer auth of `http request`, with their ported specs |
| A2 | fixed | `dc7be3e`: context routes read and delete the context stores |
| A3 | fixed | `dc7be3e`: `GET /icons` lists the icon files |
| A4 | fixed | `dc7be3e`, `71a8c65`: the deploy handlers do not log the payload |
| A5 | fixed | `dc7be3e`: a deploy with an old `rev` gets HTTP 409 |
| A6 | fixed | `0cf19f9`: `istype` `json` parses the value. An unknown type gives `false`, as Upstream `typeof a === b` |
| A7 | fixed | `dc7be3e`: the Registry keeps the `enabled` state of the Node sets |
| A8 | fixed now | `78593f7`: `check_patch` removed from `build.rs` |
| A9 | fixed now | `12f3218`: no `unwrap()` on a status in `/comms`. The Python module returns a `RuntimeError` |
| A10 | fixed now | `1e7a8ca`: the pop-out debug window links the CSS files of `editorTheme.page.css`. Test `debug_view_links_the_theme_css` |
| A11 | fixed | `05aa1ba`: a Subflow without an instance loads |
| A12 | fixed | `dc7be3e`: `GET /flows/state` answers `{"state":"start"}` or `{"state":"stop"}` |
| A13 | fixed now | `25674f4`: the `pnex-flow-nodes-dummy` plug-in removed |
| A14 | fixed | `71a8c65`: the static, icon, library and locale routes refuse a path out of their directory |
| A15 | fixed | `71a8c65`: a deploy needs `Content-Type: application/json` |
| A16 | fixed | `22e6d54`: `adminAuth`, `httpNodeAuth` and `https` (D19) |
| A17 | fixed | `9128083`: `credentials.js` port and `GET /credentials/:type/:id`. `2f00c69`: `mqtt-broker` reads `credentials.user` |
| A18 | fixed | `756bb4e`: atomic save after a deploy that works, one deploy at a time |
| A19 | fixed now | `e2e8649`: the wires of a flow are set after all its Nodes are built. Test `a_wire_loop_runs` |
| A20 | fixed now | `4d32524`: a start after a stop builds the Nodes again. Test `stop_then_start_runs_the_flows_again` |
| A21 | fixed now | `22fa956` refuses a cyclic message (D24). `955e5c5` returns the error of a throwing getter. Test `cyclic_message_and_throwing_getter_are_errors` |
| A22 | fixed now | `9daec3c`: env expressions with the Upstream regular expressions. Test `env_expressions_as_upstream` |
| A23 | fixed now | `0419eeb`: `sync_all` before the rename, and no flush race. The 20 `localfs` tests pass |
| A24 | fixed | `b23f85b`: a stable hash for the ids that are not hexadecimal |
| A25 | fixed | `2790ea0`: the `http in` routes share the server of the Editor (D25). The body read has a limit |
| A26 | fixed, decision D27 | `2f00c69`: TLS from the `tls-config` Node. The inbound queue stays without a limit, as MQTT.js (D27) |
| A27 | fixed now | `52f9ba5`: the `template` Node on mustache.js semantics, with `flow`, `global` and `env`. The specs assert the payloads |
| A28 | fixed | `887085d`, `ab29f8b`, `2790ea0`: parse by content type, `Bytes` bodies, `persist`, `insecureHTTPParser`, `followRedirects` |
| A29 | fixed now | `023920d`: the XML Node uses the xml2js parser and builder rules. `ed847a3`: `tcp in` keeps the tail until its delimiter |
| A30 | fixed, fixed now | `3a5c34d`: SIGTERM stops the flows. `78593f7`: git hash, tarball, `--bind` and README |
| A31 | fixed, fixed now | `dc7be3e`: `PUT /flow/:id` deploys on the running Engine. `aeb1a07`: a `/comms` connection that lags skips the lost messages and stays open. No automatic test: the lag depends on the load |
| A32 | fixed now | `d8dd0ae`: `src/commands`, the unused comms helpers and seven unused dependencies removed. `utils/graph.rs` stays: `utils/topo.rs` uses it |

## 3. Other changes of the closure

| Item | Status | Evidence |
|---|---|---|
| Partial deploy of a changed group | fixed now | `9eb4469`: only the Nodes of the group restart, as Upstream `diffConfigs`. Test `a_changed_group_restarts_its_nodes_only` |
| Node set names of the serial Plug-in | fixed now | `235363c`: one Node set `node-red-node-serialport/serialport`, as the Upstream package |
| Serial Nodes on a real device | manual test | `compatibility.md` §7 |

## 4. Counts

| Status | Findings |
|---|---|
| fixed | 17 |
| fixed now | 12 |
| fixed, with a decision | 1 (A26, D27) |
| fixed before and now | 2 (A30, A31) |
