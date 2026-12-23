# AI Nodes

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Build features | `compatibility.md` §3.3 |
| Lots of the Connectors | `connectors.md` §3.7 |
| `postgres` Node, for the vectors | `databases.md` §3.4 |

## 1. Summary

This doc gives the contract of the AI Nodes: a language model, an Agent with Tools, an MCP client and embeddings. Node-RED has no core Node for them, so there is no Upstream behaviour to copy and no Spec test (D45). The Plug-in `node-plugins/pnex-flow-nodes-ai` has the Nodes, their Editor files and their tests. The cargo feature is `nodes_ai`.

## 2. Concepts

- **Model**: a language model behind an HTTP API. An `ai-model` Node says where it is.
- **Agent**: an `ai agent` Node. It sends a task to a Model and does the Tool calls that the Model asks for.
- **Tool**: a function that a Model can call. It has a name, a description and a JSON schema for its input.
- **Step**: one request of an Agent to its Model.
- **Session**: the turns of one conversation. A turn is one task and its last answer.
- **MCP**: the Model Context Protocol. An MCP server offers Tools.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    msg[Msg] --> agent[ai agent]
    agent <-->|Step| model[Model API]
    agent -->|input| tool[ai tool]
    tool --> nodes[Nodes of the Flow]
    nodes --> back[link out, return]
    back -->|result| agent
    agent <-->|permitted Tools| mcp[MCP server]
    agent <-->|Session| ctx[Context]
    agent --> next[next Node]
```

## 3. Operation

### 3.1 Nodes

| Node | Task |
|---|---|
| `ai-model` | configuration: API, address, name and key of a Model |
| `ai-mcp-server` | configuration: address, token and permitted Tools of an MCP server |
| `ai chat` | one question, one answer. The answer can be an object that matches a JSON schema |
| `ai agent` | a task that can need Tools |
| `ai tool` | the start of a Flow that is a Tool |
| `ai embedding` | the vector of a text |

Each Node works on one Msg at a time (D4). To ask more than one question at the same time, use more than one Node.

### 3.2 Model

`ai-model` knows two wire protocols (D45).

| `provider` | Request | Servers |
|---|---|---|
| `openai` | `POST <url>/chat/completions` | OpenAI, and the servers with a compatible API: Ollama, vLLM |
| `anthropic` | `POST <url>/v1/messages`, version `2026-10-21` | Anthropic |

| Property | Meaning | Default |
|---|---|---|
| `url` | the address before the path of the request | `https://api.openai.com/v1`, `https://api.anthropic.com` |
| `model` | the name of the Model. The Node has no list of names | necessary |
| `apiKey` | the key, in the Credentials | necessary with the default `url` |
| `maxTokens` | the limit of one answer, with the thinking of the Model | 16000 for `anthropic`, the limit of the server for `openai` |
| `timeout` | seconds for one request | 300 |

`openai` sends the limit as `max_completion_tokens`. An older server can ignore this name. A local server usually needs no key: `http://localhost:11434/v1` is the address of Ollama.

The Node has no property for the temperature. The new Anthropic API refuses it.

### 3.3 Questions

`ai chat` has the typed properties `prompt` (default `msg.payload`), `system` and `images`. An image is a Buffer (PNG, JPEG, GIF, WebP) or an `https` URL, or an array of them. The server of the Model loads the URL, not the Node.

`msg.payload` is the answer. `msg.ai` has `model` and `usage`: `inputTokens`, `outputTokens` and `cachedTokens`. `inputTokens` includes the tokens of the cache.

With `schema`, `msg.payload` is an object. The Node sends the schema to the Model and also checks the answer. Each provider accepts a part of JSON Schema only. Each object needs `"additionalProperties": false`, and OpenAI wants all the properties in `required`. When the provider refuses a schema, the error of the provider goes to the `catch` Node.

These answers are errors, and `msg.ai` still has the usage:

- a refusal of the Model,
- an answer that a limit cut,
- an answer that is not JSON or does not match the schema,
- an answer without token usage.

### 3.4 Agent

```mermaid
sequenceDiagram
    participant A as ai agent
    participant M as Model
    participant T as Tool Flow
    A->>M: task, Tools
    M-->>A: Tool calls
    A->>A: check the limits, the names and the inputs
    par each call
        A->>T: Msg with the input
        T-->>A: link out, return
    end
    A->>M: all the results
    M-->>A: last answer
```

`ai agent` has `prompt` and `system` as `ai chat`. `msg.payload` is the last answer. `msg.ai` also has `steps`, and `tools` with the name of each Tool call.

| Limit | Property | Default |
|---|---|---|
| Steps | `maxSteps` | 10 |
| tokens, input and output of all the Steps | `maxTokens` | 100000 |
| time | `maxTime` | 300 s |
| Tool calls in one answer | - | 16 |
| characters of one Tool result | - | 100000. The Model sees that the text is cut |

At a limit, the Agent stops with an error before the next Tool. The last Step can go over `maxTokens`, because its usage comes with its answer.

`msg.ai.tools` tells which Tools ran before an error. Read it before a Flow sends the task again.

### 3.5 Tools

A Tool is a part of a Flow (D46). It starts at an `ai tool` Node and ends at a `link out` Node in the mode *Return to calling link node*. All the Nodes and Connectors can be between them.

1. Add an `ai tool` Node. Give the name, the description and the input schema.
2. Connect the Nodes that do the work.
3. Put the result in `msg.payload`.
4. End with a `link out` Node in the mode *Return to calling link node*.
5. In the `ai agent` Node, select the Tool.

The Flow gets a copy of the Msg of the Agent. `msg.payload` is the input, and `msg.tool` has the `name` of the Tool and the id of the `agent`.

The Agent checks the input with the schema first. An unknown Tool, an input that does not match and an error of the Tool go to the Model as an error result. The Model can then correct its call. The Flow gets correct inputs only.

To give an error of the Flow to the Model, connect a `catch` Node to the same `link out` Node. Without it, the Model gets an error after the `timeout` of the Tool (default 30 s).

**Caution:** After a timeout, the Flow continues its work. The Agent does not stop it and ignores its late result.

An Agent in a Subflow can use the Tools of the same Subflow, and the Tools of a Flow. A missing Tool, or two Tools with one name, give a Node error at the start.

### 3.6 MCP server

`ai-mcp-server` uses the Streamable HTTP transport. `tools` is the list of the permitted Tools, with their exact names. An empty list is a deploy error. The Model does not see the other Tools of the server.

The Node speaks version `2026-07-28`. When the server does not know it, the Node uses the `initialize` handshake (`2025-11-25`, `2025-06-18`, `2025-03-26`). `tools/list` finds the version, never a Tool call.

The Agent reads the list of Tools for each Msg. A missing Tool, an incorrect schema or an incorrect `x-mcp-header` is an error, and the Agent does not start. A character of a name that the Model API refuses becomes `_`.

The Model gets the text of a result. Images and sound give a short note, not their data.

### 3.7 Sessions

With `session`, an Agent keeps the last `maxTurns` turns (default 10) of each Session. The value of `session` is the name of the Session, for example the id of a chat. An empty name is an error, because all the persons would share one Session.

The Sessions are in the Context of the Node, in the default Context store. Their key is `aiMemory`. One Agent keeps 100 Sessions and 1 MB at most. The oldest Session goes first. To keep the Sessions after a restart, use a default store with files.

A Session has the text of the task and of the last answer. It has no Tool calls and no thinking, because the Anthropic API refuses old thinking after a change of the history.

**Caution:** The Context has the texts of the persons as clear text. Clear the Context when a person asks for it.

### 3.8 Search by meaning

`ai embedding` gives an array of numbers for a text, and an array of vectors for an array of 1 to 2048 texts. It needs a Model with `provider` = `openai`. `dimensions` asks for a shorter vector.

The vectors go in PostgreSQL with the extension pgvector. There is no store Node: the `postgres` Node is sufficient.

```sql
CREATE EXTENSION IF NOT EXISTS vector;
CREATE TABLE docs (id bigserial PRIMARY KEY, body text, embedding vector(1024));
CREATE INDEX ON docs USING hnsw (embedding vector_cosine_ops);
```

To store a text:

1. Put the text in `msg.body` and in `msg.payload`.
2. Connect an `ai embedding` Node with `dimensions` = 1024.
3. Connect a `postgres` Node with the JSONata Parameters `[body, [payload]]` and this query:

```sql
INSERT INTO docs (body, embedding) VALUES ($1, $2::text::vector)
```

To search, make the vector of the question, and use the JSONata Parameters `[[payload]]` with this query:

```sql
SELECT id, body FROM docs ORDER BY embedding <=> $1::text::vector LIMIT 5
```

The cast through `text` is necessary, because the Node sends the vector as JSON text. An HNSW index accepts 2000 dimensions at most. To give the search to an Agent, put these Nodes behind an `ai tool` Node.

### 3.9 Errors and second attempts

| Event | Behaviour |
|---|---|
| Model: HTTP 429, 503 or 529 with `Retry-After`, or with `x-should-retry: true` | wait, then send again. 4 attempts, and 60 s for one wait at most |
| Model: another error, a timeout or a lost connection | error, no second attempt |
| Tool or MCP call | never a second attempt by the Agent. The Model gets the error |
| redirect | error. The Node does not follow it |
| answer larger than 16 MB | error |
| stop | the Node closes the request at once, and the Msg gets an error |

**Caution:** The Model can decide to call a Tool again after an error. Make a Tool with an effect safe to repeat, for example with a unique key.

### 3.10 Security

**Danger:** A text that a Model reads can contain instructions from an attacker. This is a prompt injection. The text can be a mail, a web page, a Tool result or the description of an MCP Tool. No system text prevents this. Give an Agent only the Tools that the author of such a text may use. Do not give one Agent private data, texts from outside and a Tool that sends data out.

**Danger:** The output of a Model is not trusted. Do not use it as code, as SQL, as a command or as HTML. Send it as a Parameter of the `postgres` Node, never in the text of the query.

The Agent calls only the Tools that the user attached. The schema checks the form of an input, not its intention. Put your own check in the Flow of the Tool:

1. After the `ai tool` Node, add a `switch` Node with the permitted values. An example is a list of addresses.
2. Connect the permitted output to the Node with the effect.
3. Connect the other output to a `change` Node that sets `msg.payload` to `refused`, then to the `link out` Node.

To let a person decide:

1. In the Flow of the Tool, store the input with a unique id. Do not do the work.
2. Send the input and the id to the person, for example with the Slack Connector.
3. Return `waiting for approval` to the Agent.
4. In another Flow, start at the answer of the person. Check who gave it, then do the work with the stored input.

An MCP Tool has no Flow before it. Permit only the MCP Tools that need no check.

The key of a Model and the token of an MCP server are in `flows_cred.json` only. They go to the configured address and to no other one. The Nodes replace them with `***` in an error, and in an answer of the server when they have 16 characters or more. With a key, `http` is possible for the local machine only.

### 3.11 Out of scope

| Not supported | Reason |
|---|---|
| MCP with stdio | a Flow would start programs on the device. Most of them need Node.js or Python |
| MCP: old HTTP+SSE transport, resources, prompts, requests to the user | the transport is deprecated. An Agent needs Tools only |
| Tools that run on the servers of the provider | they go around the Tools that the user attached |
| streaming of the answer | a Msg is a complete value |
| a list of Models, prices | they change each month |
| a vector store Node | `postgres` does it (§3.8) |
| embeddings with `anthropic` | the provider has no such API |
| fine-tuning, batches, sound, image creation | use the `http request` Node |

## 4. Requirements

1. A Tool must run only when the user attached it and its input matches the schema.
2. A Tool must not run after an answer that is refused or not complete.
3. An Agent must stop at each of its limits before the next Tool.
4. A Tool call must never go out two times for one call of the Model.
5. A key must not be in a log, an error or a Msg, and must go to the configured address only.
6. A stop must close a running request.
7. Each call of the Model must have one result, in the order of the calls.

## 5. Decisions

- **D45 AI Nodes of our own, with two wire protocols and no SDK** (`overview.md`).
- **D46 A Tool is a Flow that ends at a `link out` Node** (`overview.md`).

## 6. Interfaces

| Interface | Place |
|---|---|
| cargo feature | `nodes_ai`, in `full` |
| HTTP client for a Plug-in | `pnex_flow_core::runtime::nodes::network_nodes::http_exchange` |
| return of a `link out` Node to a Plug-in | `FlowNodeBehavior::link_return` |
| tests with mock servers | `cargo test -p pnex-flow-nodes-ai` |
| test with the binary | `cargo test --features full --test ai` |
| pgvector test | `PNEX_FLOW_TEST_PGVECTOR=<host>:<port> cargo test -p pnex-flow-nodes-data --test postgres` |

The new direct dependencies are `jsonschema` (the `json` Node has it already), `httpdate`, `base64` and `url`. All of them were in the build before. The binary grows by 0.7 MB (26.8 MB to 27.6 MB).

## 7. Remaining work

- Check the Nodes with a real Model of each provider, and with Ollama and vLLM.
- One Agent has one MCP server.
- The Nodes use no HTTP proxy and no `tls-config` Node.
- An MCP server that keeps its stream open after the answer gives a timeout.
- The effort of the thinking has no property.
- Benchmark of the lot.
