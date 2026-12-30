# Bugs reported to Node-RED, 2026-12-30

## 1. Summary

This record lists the bugs that users report to `node-red/node-red`, and tells which of them PNeX Flow has. The source is the list of 224 open issues and 166 open pull requests of 2026-12-30. Node-RED 5.0.12 is the latest release.

Each bug of the runtime or of a core Node has one of these states:

- **fixed**: the bug occurred in PNeX Flow. A commit of this record corrects it, with a test.
- **open**: the bug occurs in PNeX Flow. It is not corrected.
- **not present**: a test or the code shows that PNeX Flow does not have the bug.
- **by design**: the Node-RED team says that the behaviour is correct, and PNeX Flow does the same.
- **to check**: nobody examined it in PNeX Flow.

The tests are `tests/nodes/test_upstream_issues.py` and `tests/editor_api/test_upstream_issues.py`. The name of each test has the number of the issue.

## 2. Fixed

PNeX Flow is different from Node-RED 5.0.12 on these points, until Upstream corrects them.

| Number | Node or part | Bug | Correction |
|---|---|---|---|
| #3933, PR #6020 | `join` | With a timeout, no count and `accumulate`, the Node sends one Msg and then stops | Without a count, the next Msg starts a new group |
| #3983, PR #6236 | `split` | A `complete` Node fires before the end of a text stream is sent. Text and Buffer inputs release each other | The input is done when its last part is sent. Text and Buffer inputs have separate lists |
| #4532 | JSONata | The word `msg` in a text changes the root of the expression, and `payload` gives nothing | The legacy root applies only when the expression reads the name `msg` |
| #4573, PR #6016 | `csv` | With `include_empty_strings`, CRLF and the final line break give empty rows | CRLF is one line break. A final line break starts no row |
| #5101, PR #5876 | `join` | Each new value for the same key keeps its Msg in memory until the group is complete | The Msg that a new value replaces is done at once |
| #5324 | `delay` | A `flush` Msg that has `_event` (from a link Node) also goes out as data | `_msgid` and `_event` do not make a Msg data |
| #5356, #3693, PR #5780 | `http in` | `httpAdminCors` answers the preflight of a Node route in place of `httpNodeCors` | `httpNodeCors` answers when a Node route takes the requested method |
| #6007, PR #6133 | `split` | A Buffer that ends with the delimiter gives one part less than `parts.count`, and `join` waits forever | The empty last part goes out, as for a text |
| #6142, PR #6148 | Credentials | A Node with blank Credentials gets an empty entry in `flows_cred.json` | No entry |
| PR #6052 | `exec` | In spawn mode, a program that does not exist gives no error to the `catch` Node | The error goes to the `catch` Node. The third output still gives the return code |
| PR #6054 | `batch` | In concat mode, the "too many" error goes to the wrong Msg. In PNeX Flow, the Msg was random | The error goes to the Msg that caused it |
| PR #6239 | `batch` | A topic that is in the list two times drops the next group | A repeated topic repeats the output and uses one group |

Two bugs of PNeX Flow only came out of these tests:

- `delay`: a `flush` Msg with a `_msgid` also went out as data. Upstream does not do that.
- `csv`: with CRLF, the "skip lines" option counted each line two times. Upstream counts LF only.

## 3. Open

| Number | Node or part | Bug | Next step |
|---|---|---|---|
| #5250, PR #5872 | `websocket-client` | The Node does not use the proxy of the environment, and does not say so | Connect through the `CONNECT` tunnel of `http request` |
| #2379, PR #2382 | `mqtt-broker` | With a `mqtts://` URL and TLS not enabled in the Node, the certificate of the broker is not verified | The user decides: the correction stops the flows that use a self-signed certificate |
| #4678, PR #6200 | `debug` | An object with more than 1000 keys goes to the Editor without truncation | Wait for Upstream: the Editor of 5.0.12 cannot show a truncated object |

## 4. Not present

| Number | Node or part | Evidence |
|---|---|---|
| #6209, PR #6210 | `delay`, `msg.rate` by topic | Test `test_6209_delay_queue_rate` |
| #6204, PR #6205 | `csv`, line break in a value | Test `test_6204_csv_multiline` |
| #6031, PR #6032 | `rbe`, reset with another topic property | Test `test_6031_rbe_reset` |
| #5953, PR #6134 | Buffer shared by two branches | Test `test_5953_buffer_isolated` |
| #4343, PR #6137 | Stack in the answer to an invalid URL | Test `test_4343_an_invalid_url_parameter_gives_no_stack` |
| #4255 | `html`, accents | Test `test_4255_html_accents`. Upstream corrected it in 5.0.12 |
| #2528 | `trigger`, repeat time from an environment variable | Test `test_2528_trigger_env_loop`. The bug is in the edit dialog |
| PR #6049, PR #6233 | `delay`, `flush` with a number by topic | Test `test_flush_count_from_js` |
| PR #6055 | `trigger`, date of the second output | Test `test_6055_trigger_date` |
| PR #6060 | `change`, boolean in the Context | Test `test_6060_change_ctx_bool` |
| PR #6242 | `file in`, multibyte character between two reads | Test `test_6242_file_lines_multibyte` |
| #6154, PR #6155 | `/comms`, a client that stops reading | Code: the queue of a connection holds 100 messages (D29) |
| PR #6057 | `http request`, shared `redirectList` | Code: the list belongs to one request |
| PR #6058 | `switch`, pending count in repair mode | Code: the count goes down by the number of input Msgs |
| PR #6235 | `join`, zeros at the end of a Buffer | Code: the length comes from the parts |
| #5595, PR #6061 | `adminAuth.tokens` as a function | Out of scope: PNeX Flow refuses the function (`compatibility.md` §6) |
| #5454, #5452, #4956 | Races of the JavaScript runtime and of its test helper | Not applicable: the code is not the same |
| #6011, #6012, #6013, #4541, #5840 | External modules and plug-ins | Not applicable: no JavaScript modules (D5) |
| #5930 | Crash on `ETIMEDOUT` | Not applicable: the fault is in a third-party Node |

## 5. By design

| Number | Subject |
|---|---|
| #5962 | Two `mqtt in` Nodes with overlapping topics on one broker get each Msg two times |
| #4659 | `switch`: "otherwise" must be the last rule |
| #3913 | `file in`: a final line break gives an empty last line |
| #3554 | The file Context keeps JSON values only |
| #1290 | `websocket out`: a Msg with `_session` goes to that client only |
| #5011 | `complete` does not fire for a Node that starts a flow |
| #2864 | `mqtt out` keeps no queue while the broker is disconnected |

## 6. To check

| Number | Node or part |
|---|---|
| #4018, PR #6202, PR #5869 | `tcp request`: a payload that is a number or `null` |
| #5453, PR #5460 | `file`: error of a write in append mode |
| PR #6051 | `change`: an invalid regular expression gives two errors |
| PR #6053 | `websocket in`: `null` in whole-message mode |
| PR #6056 | `mqtt-broker`: `userProperties` of the last will |
| PR #6243 | Node modules that are disabled and then removed |
| PR #6245, #6014, #6036, #5938, #2347 | Projects: commit text that starts with `-`, conflict markers, history, remote branches, Credentials file |
| #4509 | `mqtt-broker`: time to see that the network is off |
| #4106 | Global Context: a deleted property of an initial value |
| #3490 | `function`: unknown Context store, the warning does not name the Node |
| #3250, PR #6232 | File Context: a value that is too large |
| #2912 | `join`: reduce mode counts repeated parts |
| #2700 | JSONata: `payload[..][]` changes the array for the next Node |
| #3102, #4968 | `http request`: redirect after a `POST`, request refused since 4.0 |
| #4150, #3957 | `http request`: errors to the `catch` Node, payload with `msg.method` |
| #676 | `http in`: invalid JSON body |
| #188 | `inject`: change to and from summer time |
| #5217 | `udp in` with text output and `mqtt out` |
| #3062 | `udp in`: multicast stops after four minutes |
| #6139 | Subflow: a Config node property does not take its default value. Examine the App |

## 7. Not examined

The other open issues are requests for new features, questions on the documentation, or bugs of the Node-RED Editor. PNeX Flow does not change the Editor (D35). The corrections come with the next Node-RED release (D12).
