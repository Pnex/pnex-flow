#!/usr/bin/env python3
"""Make the Manifests of the Connector catalog (docs/architecture/connectors.md §3.9).

    connector_gen.py look <spec> [text]     operations of a specification, with their fields
    connector_gen.py generate [id ...]      selection file -> Manifest and mock test cases
    connector_gen.py check [id ...]         the same, but only compare with the files
    connector_gen.py table                  the table of the services in the docs

The input is `connectors/selections/<id>.yaml` and, when it has a `spec`, the official
specification: OpenAPI 3, Swagger 2, a Google discovery document or a GraphQL schema. A specification is data: it is
in `target/connector-specs/`, not in the repository. `selections/specs.json` records its version,
date and SHA-256. Without a `spec`, the author gives the type of each field and the pages of the
documentation (`source`).
"""

import argparse
import datetime
import hashlib
import json
import re
import sys
import urllib.parse
import urllib.request
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
CATALOG = ROOT / "connectors"
CACHE = ROOT / "target" / "connector-specs"
TABLE = ROOT / "docs" / "architecture" / "connectors-catalog.md"
METHODS = ("get", "post", "put", "patch", "delete")
# The keys of a selection that go to the Manifest without a change.
TOP = ("id", "name", "info", "source", "hosts", "baseUrl", "settings", "bodyType", "headers", "color", "icon", "logins", "errors")
OPERATION = ("info", "baseUrl", "query", "headers", "body", "bodyType", "result", "pagination", "response", "errorList")


class Problem(Exception):
    """The selection and the specification do not agree."""


def no_braces(path):
    return re.sub(r"\{[^}]*\}", "{}", path)


def below(full, base):
    """Whether the path `full` is below `base`. A fixed part of `base` can be a parameter: `/users/me`."""
    pairs = list(zip(no_braces(full).split("/"), no_braces(base).split("/")))
    return len(pairs) == len(base.split("/")) and all(a in (b, "{}") for a, b in pairs)


def split_url(manifest, url):
    """The parts of a URL. A setting can be the address of a server."""
    for setting in manifest.get("settings", []):
        if setting.get("server"):
            url = url.replace(f"{{{setting['name']}}}", "https://server.invalid")
    return urllib.parse.urlsplit(url)


# ---- The specification


def from_discovery(doc):
    """A Google discovery document as OpenAPI."""

    def schema(node):
        if isinstance(node, list):
            return [schema(item) for item in node]
        if not isinstance(node, dict):
            return node
        out = {key: schema(value) for key, value in node.items() if key != "required" or not isinstance(value, bool)}
        if isinstance(node.get("$ref"), str):
            out["$ref"] = "#/components/schemas/" + node["$ref"]
        return out

    paths = {}

    def walk(node):
        for method in node.get("methods", {}).values():
            path = "/" + doc["servicePath"] + re.sub(r"\{\+", "{", method["path"])
            parameters = [
                {"name": name, "in": p["location"], "required": p.get("required", False), "schema": schema(p)}
                for name, p in {**doc.get("parameters", {}), **method.get("parameters", {})}.items()
            ]
            body = {"application/json": {"schema": schema(method["request"])}} if "request" in method else None
            reply = {"application/json": {"schema": schema(method["response"])}} if "response" in method else {}
            paths.setdefault(path, {})[method["httpMethod"].lower()] = {
                "summary": method["id"],
                "parameters": parameters,
                **({"requestBody": {"content": body}} if body else {}),
                "responses": {"200": {"content": reply}},
            }
            # Two methods can have the same `{+name}`. Their `flatPath` is not the same.
            flat = "/" + doc["servicePath"] + method.get("flatPath", method["path"])
            ids = [{"name": n, "in": "path", "schema": {"type": "string"}} for n in re.findall(r"\{(\w+)\}", flat)]
            others = [p for p in parameters if p["in"] != "path"]
            paths.setdefault(flat, {}).setdefault(
                method["httpMethod"].lower(), {**paths[path][method["httpMethod"].lower()], "parameters": ids + others}
            )
            upload = method.get("mediaUpload", {}).get("protocols", {}).get("simple")
            if upload:
                file = {"*/*": {"schema": {"type": "string", "format": "binary"}}}
                paths.setdefault(upload["path"], {})[method["httpMethod"].lower()] = {
                    "summary": method["id"] + " (file)",
                    "parameters": parameters,
                    "requestBody": {"content": file},
                    "responses": {"200": {"content": reply}},
                }
        for child in node.get("resources", {}).values():
            walk(child)

    walk(doc)
    schemas = {name: schema(value) for name, value in doc.get("schemas", {}).items()}
    return {
        "info": {"version": f"{doc['version']} {doc['revision']}"},
        "servers": [{"url": doc["rootUrl"].rstrip("/")}],
        "paths": paths,
        "components": {"schemas": schemas},
    }


def from_swagger(doc):
    """The operations of Swagger 2 as OpenAPI 3. The schemas stay at `#/definitions`."""
    for item in doc["paths"].values():
        shared = item.pop("parameters", [])
        for method in METHODS:
            if method not in item:
                continue
            operation = item[method]
            parameters, form = [], {}
            required = []
            for p in shared + operation.get("parameters", []):
                p = resolve(doc, p)
                if p["in"] == "body":
                    operation["requestBody"] = {"content": {"application/json": {"schema": p.get("schema", {})}}}
                elif p["in"] == "formData":
                    form[p["name"]] = {"type": "string", "format": "binary"} if p.get("type") == "file" else p
                    required += [p["name"]] if p.get("required") is True else []
                else:
                    parameters.append({**p, "schema": {k: v for k, v in p.items() if k != "required"}})
            operation["parameters"] = parameters
            if form:
                form = {name: {k: v for k, v in p.items() if k != "required"} for name, p in form.items()}
                mime = (operation.get("consumes") or ["application/x-www-form-urlencoded"])[0]
                schema = {"type": "object", "properties": form, "required": required}
                operation["requestBody"] = {"content": {mime: {"schema": schema}}}
            for reply in operation.get("responses", {}).values():
                if "schema" in reply:
                    reply["content"] = {"application/json": {"schema": reply["schema"]}}
    doc["servers"] = [{"url": f"https://{doc.get('host', '')}{doc.get('basePath', '')}".rstrip("/")}]
    return doc


def resolve(doc, node):
    """Follow the local `$ref` of a node."""
    for _ in range(20):
        if not isinstance(node, dict) or not isinstance(node.get("$ref"), str):
            return node if isinstance(node, dict) else {}
        ref = node["$ref"]
        if not ref.startswith("#/"):
            raise Problem(f"the reference `{ref}` is not in the document")
        node = doc
        for part in ref[2:].split("/"):
            part = urllib.parse.unquote(part).replace("~1", "/").replace("~0", "~")
            node = node[int(part)] if isinstance(node, list) else node.get(part, {})
    raise Problem(f"too many references from `{ref}`")


class Spec:
    def __init__(self, doc, server=None):
        if "discoveryVersion" in doc:
            doc = from_discovery(doc)
        elif "swagger" in doc:
            doc = from_swagger(doc)
        if not isinstance(doc, dict) or not isinstance(doc.get("paths"), dict):
            raise Problem("not an OpenAPI document: `paths` is missing")
        self.doc = doc
        self.version = str(doc.get("info", {}).get("version", ""))
        self.servers = [server] if server else [s["url"] for s in doc.get("servers", [])]

    def find(self, method, path):
        """The operation: the names between braces can be different."""
        if method.lower() not in METHODS:
            return None
        for known in [path, *(p for p in self.doc["paths"] if no_braces(p) == no_braces(path))]:
            item = resolve(self.doc, self.doc["paths"].get(known))
            if method.lower() in item:
                return known, item, item[method.lower()]
        return None

    def parameters(self, item, operation):
        out = {}
        for p in item.get("parameters", []) + operation.get("parameters", []):
            p = resolve(self.doc, p)
            schema = p.get("schema") or next(iter(p.get("content", {}).values()), {}).get("schema", {})
            required = bool(p.get("required")) or p["in"] == "path"
            known, needed, free = self.properties(schema)
            # The default style: each property of the object is a parameter, and the object has no name.
            # With `content` in place of `schema`, the value is one JSON text.
            exploded = "content" not in p and p.get("style", "form") == "form" and p.get("explode", True)
            if p["in"] == "query" and known and not free and exploded:
                out.update({("query", name): (value, required and name in needed) for name, value in known.items()})
            else:
                out[(p["in"], p["name"])] = (schema, required)
        return out

    def body(self, operation, kind=None):
        """The content type and the schema of the body, first of the `bodyType` `kind`."""
        content = resolve(self.doc, operation.get("requestBody")).get("content", {})
        for wanted in (kind or "json", "json", "form-urlencoded", "multipart", ""):
            for mime, media in content.items():
                if wanted in mime:
                    return mime, media.get("schema", {})
        return None, {}

    def response(self, operation):
        for status, reply in sorted(operation.get("responses", {}).items(), key=lambda r: str(r[0])):
            if str(status).startswith("2") or str(status) == "default":
                for mime, media in resolve(self.doc, reply).get("content", {}).items():
                    if "json" in mime or mime == "*/*":
                        return media.get("schema", {})
        return None

    def parts(self, schema, depth=0):
        """The schema and the ones that `allOf`, `oneOf` and `anyOf` add, with True for a choice."""
        schema = resolve(self.doc, schema)
        yield schema, False
        if depth < 8:
            for key in ("allOf", "oneOf", "anyOf"):
                for part in schema.get(key) or []:
                    for inner, choice in self.parts(part, depth + 1):
                        yield inner, choice or key != "allOf"

    def properties(self, schema):
        """The properties, the required ones, and True when the object can have other ones."""
        known, required, free = {}, set(), True
        for part, choice in self.parts(schema):
            for name, value in (part.get("properties") or {}).items():
                # Each alternative can have its own schema for the same name.
                same = name not in known or known[name] == value
                known[name] = value if same else {"anyOf": [known[name], value]}
            required |= set() if choice or not isinstance(part.get("required"), list) else set(part["required"])
        if known:
            free = any(part.get("additionalProperties") not in (None, False) for part, _ in self.parts(schema))
            # Such a value is required in the response only.
            required = {name for name in required if not (known.get(name) or {}).get("readOnly")}
        return known, required, free

    def kinds(self, schema):
        kinds = set()
        for part, _ in self.parts(schema):
            kind = part.get("type")
            found = kind if isinstance(kind, list) else [kind] if kind else []
            if not found and "enum" in part:
                found = ["string"] if all(isinstance(v, str) for v in part["enum"] if v is not None) else []
            if not found and "properties" in part:
                found = ["object"]
            is_file = "binary" in (part.get("format"), part.get("contentEncoding"))
            kinds |= {"binary" if k == "string" and is_file else k for k in found}
        kinds.discard("null")
        return {"number" if k == "integer" else k for k in kinds}

    def options(self, schema):
        """The texts of the `enum`, or of all the ones of a choice."""
        found = []
        for part, _ in self.parts(schema):
            values = [v for v in part.get("enum") or [] if v is not None]
            if all(isinstance(v, str) for v in values):
                found += [v for v in values if v and v not in found]
        return found

    def descend(self, schema, path):
        """The schema at `a.b`, None for a place that the specification leaves open."""
        required = True
        parts = path.split(".") if path else []
        for i, name in enumerate(parts):
            if name.isdigit() and "array" in self.kinds(schema):
                schema = next((p["items"] for p, _ in self.parts(schema) if "items" in p), {})
                continue
            known, needed, free = self.properties(schema)
            if name not in known:
                rest = ".".join(parts[i:])
                if rest in known:
                    return known[rest], rest in needed
                if free:
                    return None, False
                raise Problem(f"`{path}` is not in the specification. Known here: {', '.join(sorted(known))}")
            required = required and name in needed
            schema = known[name]
        return schema, required


def download(url):
    request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (connector-gen)"})
    with urllib.request.urlopen(request, timeout=180) as reply:
        return reply.read()


def introspect(url):
    """The schema of a GraphQL server, from the standard introspection query."""
    import graphql

    query = json.dumps({"query": graphql.get_introspection_query(descriptions=False)}).encode()
    headers = {"User-Agent": "Mozilla/5.0 (connector-gen)", "Content-Type": "application/json"}
    with urllib.request.urlopen(urllib.request.Request(url, query, headers), timeout=180) as reply:
        return reply.read()


class GraphQl:
    """A GraphQL schema: the text of the schema language, or the result of an introspection."""

    version = "GraphQL"

    def __init__(self, text):
        import graphql

        self.g = graphql
        try:
            if text.lstrip().startswith("{"):
                data = json.loads(text)
                self.schema = graphql.build_client_schema(data.get("data", data))
            else:
                self.schema = graphql.build_schema(text, assume_valid=True)
        except (graphql.GraphQLError, TypeError, ValueError) as e:
            raise Problem(f"not a GraphQL schema: {e}") from e

    def kind(self, type_):
        type_ = self.g.get_nullable_type(type_)
        if self.g.is_list_type(type_) or self.g.is_input_object_type(type_):
            return "json"
        return {"Int": "number", "Float": "number", "Boolean": "boolean"}.get(type_.name, "string")

    def check(self, operation):
        """The query, the type of each variable, and the paths of the result and of the pages."""
        g = self.g
        try:
            document = g.parse(operation.get("body", {}).get("query", ""))
        except g.GraphQLError as e:
            raise Problem(f"the query: {e.message}") from e
        if errors := g.validate(self.schema, document):
            raise Problem(f"the query: {errors[0].message}")
        query = document.definitions[0]
        variables = {v.variable.name.value: v for v in query.variable_definitions}
        types = {name: g.type_from_ast(self.schema, v.type) for name, v in variables.items()}
        page = operation.get("pagination", {})
        given = {}
        for field in operation["fields"]:
            given[field.get("key", field["name"])] = field
        pages = [page.get("sizeParam"), *(n["param"] for n in page.get("next", {}).values() if isinstance(n, dict))]
        constants = [f"variables.{name}" for name in operation["body"].get("variables", {})]
        for key in [*given, *constants, *filter(None, pages)]:
            head, *path = key.split(".")
            if head != "variables" or not path or path[0] not in types:
                raise Problem(f"`{key}` is not a variable of the query")
            type_ = types[path[0]]
            for name in path[1:]:
                type_ = g.get_nullable_type(type_)
                if not g.is_input_object_type(type_) or name not in type_.fields:
                    raise Problem(f"`{key}` is not in the schema")
                type_ = type_.fields[name].type
            if key in given:
                field = given[key]
                if field.get("type", "string") != self.kind(type_):
                    raise Problem(f"`{key}` has the type `{self.kind(type_)}`")
                if g.is_non_null_type(type_) and not field.get("required"):
                    raise Problem(f"`{key}` is required")
        used = {tuple(key.split(".")[1:]) for key in [*given, *constants, *filter(None, pages)]}
        for name, type_ in types.items():
            inner = g.get_nullable_type(type_)
            wanted = [(name,)] if g.is_non_null_type(type_) and variables[name].default_value is None else []
            if g.is_input_object_type(inner) and (name,) not in used:
                wanted = [(name, n) for n, f in inner.fields.items() if g.is_required_input_field(f)]
            missing = [".".join(w) for w in wanted if not any(u[: len(w)] == w for u in used)]
            if missing or not any(u[0] == name for u in used):
                raise Problem(f"these variables have no value: {', '.join(missing) or name}")
        cursor = page.get("next", {}).get("cursor", {}).get("path")
        for path in filter(None, [operation.get("result"), operation.get("errorList"), cursor, page.get("more", "").lstrip("!")]):
            head, *names = path.split(".")
            node = query if head == "data" else None
            # A number is the place in a list: the schema has only its type.
            for name in (n for n in names if not n.isdigit()):
                nodes = node.selection_set.selections if node and node.selection_set else []
                node = next((n for n in nodes if n.kind == "field" and (n.alias or n.name).value == name), None)
            if node is None:
                raise Problem(f"`{path}` is not in the query")


def embedded(text):
    """The OpenAPI document in the data of a page of the documentation."""
    end = text.find('"openapi":"3')
    start = end
    while (start := text.rfind("{", 0, max(start, 0))) >= 0:
        try:
            doc, _ = json.JSONDecoder().raw_decode(text, start)
        except ValueError:
            continue
        if "openapi" in doc and "paths" in doc:
            return doc
    raise Problem("no OpenAPI document in the page")


def bundle(url, load):
    """One document from a specification in many files. `load` gives the text of a URL.

    A file `b.yaml` comes to `#/x-files/b.yaml`, and each `$ref` to it changes with it. The files
    must be on the server of the first one.
    """
    root, files, waiting = urllib.parse.urljoin(url, "."), {}, [url]

    def local(ref, base):
        file, _, pointer = ref.partition("#")
        target = urllib.parse.urljoin(base, file) if file else base
        if urllib.parse.urlsplit(target)[:2] != urllib.parse.urlsplit(url)[:2]:
            raise Problem(f"the reference `{ref}` is on another server")
        if target not in files and target not in waiting:
            waiting.append(target)
        name = target.removeprefix(root).replace("~", "~0").replace("/", "~1")
        return "#" + pointer if target == url else f"#/x-files/{name}{pointer}"

    def walk(node, base):
        if isinstance(node, list):
            return [walk(item, base) for item in node]
        if not isinstance(node, dict):
            return node
        return {k: local(v, base) if k == "$ref" and isinstance(v, str) else walk(v, base) for k, v in node.items()}

    while waiting:
        base = waiting[0]
        files[base] = None
        files[base] = walk(parse(load(base).decode("utf-8"), base), base)
        waiting.remove(base)
    doc = files.pop(url)
    return {**doc, "x-files": {name.removeprefix(root): files[name] for name in sorted(files)}}


def read_document(path):
    return parse(path.read_text(encoding="utf-8"), path.name)


def parse(text, name):
    if text.lstrip()[:9].lower() in ("<!doctype", "<html"):
        return embedded(text)
    try:
        return json.loads(text)
    except ValueError:
        pass
    try:
        # YAML 1.1 reads `on`, `no` and dates as other types: all the scalars but numbers and
        # booleans in full stay text.
        return yaml.load(text, Loader=TextLoader)
    except yaml.YAMLError as e:
        raise Problem(f"{name}: {e}") from e


class TextLoader(getattr(yaml, "CSafeLoader", yaml.SafeLoader)):
    pass


TextLoader.yaml_implicit_resolvers = {
    first: [(tag, regex) for tag, regex in found if not tag.endswith((":bool", ":timestamp", ":merge", ":value"))]
    for first, found in yaml.SafeLoader.yaml_implicit_resolvers.items()
}
TextLoader.add_implicit_resolver("tag:yaml.org,2002:bool", re.compile(r"^(?:true|false|True|False)$"), list("tfTF"))


def specs_of(selection, lock=None):
    """The specifications of a selection. `lock` gets what `specs.json` records."""
    found = []
    entries = selection.get("spec", [])
    for entry in entries if isinstance(entries, list) else [entries]:
        # `parts` are the other files of a specification that its authors join.
        urls = [entry["url"], *(urllib.parse.urljoin(entry["url"], part) for part in entry.get("parts", []))]
        name = hashlib.sha256("\n".join(urls).encode()).hexdigest()[:16]
        path = CACHE / f"{selection['id']}-{name}"
        if not path.exists():
            if entry.get("graphql") == "introspect":
                text = introspect(urls[0])
            elif entry.get("files"):
                # The specification refers to other files.
                text = json.dumps(bundle(urls[0], download), ensure_ascii=False).encode()
            else:
                text = b"\n".join(map(download, urls))
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text)
        if entry.get("graphql"):
            spec = GraphQl(path.read_text(encoding="utf-8"))
        else:
            spec = Spec(read_document(path), entry.get("server"))
        found.append(spec)
        if lock is not None:
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            date = datetime.date.fromtimestamp(path.stat().st_mtime).isoformat()
            lock.append({"url": entry["url"], "version": spec.version, "date": date, "sha256": digest})
    return found


# ---- From a selection to a Manifest

FIELD = re.compile(r"^(?P<label>[^*<@(]+?)(?P<required>\*)?(?: <(?P<type>\w+)>)?(?: @(?P<in>\w+))?(?: \((?P<placeholder>.+)\))?$")


def read_field(key, text):
    """`Label* <type> @place (placeholder)`, or a mapping with the same names."""
    if isinstance(text, dict):
        return dict(text)
    match = FIELD.match(str(text))
    if not match:
        raise Problem(f"field `{key}`: cannot read `{text}`")
    field = {name: value for name, value in match.groupdict().items() if value}
    if "required" in field:
        field["required"] = True
    return field


def place_schema(spec, found, key, place, body_type):
    """Where the specification has `key`: the place, the schema and if it is required."""
    _, item, operation = found
    parameters = spec.parameters(item, operation)
    if place == "header" and key == "Content-Type":
        return place, {}, False
    if place in (None, "path", "query", "header"):
        for (where, name), (schema, required) in parameters.items():
            # `created[gte]` is a part of the object `created`.
            is_part = where == "query" and key.startswith(name + "[") and not name.endswith("]")
            if (name == key or is_part) and place in (None, where) and where in ("path", "query", "header"):
                return where, {} if is_part else schema, required and not is_part
        if place is not None:
            raise Problem(f"no {place} parameter `{key}`. Known here: {', '.join(n for _, n in parameters)}")
    mime, schema = spec.body(operation, body_type)
    if mime is None:
        raise Problem(f"`{key}` is unknown, and there is no body. Known here: {', '.join(n for _, n in parameters)}")
    if place == "content":
        return "content", schema, False
    schema, required = spec.descend(schema, key)
    return "body", schema, required


def make_field(spec, found, method, path, key, text, body_type):
    given = read_field(key, text)
    unknown = set(given) - {
        "label", "required", "type", "in", "placeholder", "name", "options", "default", "base64", "slashes", "shape"
    }  # fmt: skip
    if unknown or "label" not in given:
        raise Problem(f"field `{key}`: unknown or missing {', '.join(sorted(unknown)) or '`label`'}")
    kind, options, shape = given.get("type"), given.get("options"), given.get("shape")
    place, required = given.get("in"), given.get("required", False)
    if found and place != "filename":
        try:
            place, schema, needed = place_schema(spec, found, key, place, body_type)
        except Problem as e:
            raise Problem(f"field `{key}`: {e}") from e
        # `required: false` is for a value that has an alternative. The `info` must say it.
        required = given.get("required", needed) or (needed and "required" not in given)
        # One value of a list is a text in a form and in a query.
        is_form = "form" in (spec.body(found[2], body_type)[0] or "")
        if schema:
            kinds = spec.kinds(schema)
            wanted = {
                "string": {"string", "binary"}, "number": {"number"}, "boolean": {"boolean"},
                "json": {"array", "object"}, "file": {"binary", "string"},
            }  # fmt: skip
            if kind is None:
                # Such a value is a text in any case: `a,b` for a list.
                if place in ("query", "header", "path") and kinds & {"array", "object", "string"}:
                    kinds = {"string"}
                match = [name for name, all_ in wanted.items() if kinds and kinds <= all_]
                if not match:
                    raise Problem(f"field `{key}`: give a type, the specification has {sorted(kinds)}")
                kind = "file" if kinds == {"binary"} else match[0]
            elif kind == "string" and place in ("path", "query") and kinds == {"number"}:
                pass  # The same text in a URL, and the id of some services is not only digits.
            elif kinds and not kinds & wanted[kind] and not ((place != "body" or is_form) and kinds & {"array"}):
                raise Problem(f"field `{key}`: `{kind}`, but the specification has {sorted(kinds)}")
            if kind == "string":
                known = spec.options(schema)
                if options and known and not set(options) <= set(known):
                    raise Problem(f"field `{key}`: the options are {known}")
                options = options if options is not None else known
            if kind == "json":
                shape = shape or ("array" if "array" in kinds else "object")
    if place is None:
        in_path = f"{{{key}}}" in path
        place = "path" if in_path else "query" if method in ("GET", "DELETE") else "body"
    name = given.get("name") or re.sub(r"[^A-Za-z0-9_]+", "_", key).strip("_")
    # `headers` is the name in the format of the Manifest.
    field = {"name": name, "label": given["label"], "in": "headers" if place == "header" else place}
    if key != name and place in ("query", "body", "header"):
        field["key"] = key
    if kind and kind != "string":
        field["type"] = kind
    if required or place == "path":
        field["required"] = True
    if options:
        field["options"] = options
    for more in ("default", "placeholder", "base64", "slashes"):
        if more in given:
            field[more] = given[more]
    return field, shape or "object"


def insert(body, path, value):
    *parents, last = path.split(".")
    for name in parents:
        body = body.setdefault(name, {})
    body[last] = value


def example(field, shape):
    """A value for the mock test, with characters that a request must encode."""
    kind = field.get("type", "string")
    if kind == "string":
        if "options" in field:
            return "str", field["options"][0]
        text = f"{field['name']} 1" if field["in"] in ("headers", "filename") else f"{field['name']} é&1"
        return "str", text + "/x" if field.get("slashes") else text
    if kind == "json":
        value = ["é", {"a": 1}] if shape == "array" else {"a": ["é", 1]}
        return "json", json.dumps(value, ensure_ascii=False)
    return {"number": ("num", "7"), "boolean": ("bool", "true"), "file": ("str", "file é")}[kind]


def form_pairs(name, value):
    if isinstance(value, dict):
        return [pair for key, item in value.items() for pair in form_pairs(f"{name}[{key}]", item)]
    if isinstance(value, list):
        return [pair for i, item in enumerate(value) for pair in form_pairs(f"{name}[{i}]", item)]
    text = value if isinstance(value, str) else json.dumps(value)
    return [[name, text]]


def compact(value):
    """The JSON text that the Executor writes in a part of a body."""
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def make_case(manifest, operation, shapes):
    """The request that the Executor must send for the example values, with a `limit` of 1."""
    case = {"operation": operation["id"], "fields": {}, "method": operation["method"]}
    path, query, headers, body = operation["path"], [], dict(operation.get("headers", {})), {}
    query += [[k, v] for k, v in operation.get("query", {}).items()]
    body = json.loads(json.dumps(operation.get("body", {})))
    in_headers, content, filename, has_file = {}, None, None, None
    for field, shape in zip(operation["fields"], shapes):
        kind, text = example(field, shape)
        case["fields"][field["name"]] = {"type": kind, "value": text}
        value = text if kind == "str" else json.loads(text)
        if field.get("base64"):
            import base64

            value = base64.b64encode(value.encode()).decode()
        key = field.get("key", field["name"])
        plain = value if isinstance(value, str) else json.dumps(value)
        if field["in"] == "path":
            path = path.replace(f"{{{field['name']}}}", urllib.parse.quote(plain, safe="/" if field.get("slashes") else ""))
        elif field["in"] == "query":
            query.append([key, plain])
        elif field["in"] == "headers":
            insert(in_headers, key, value)
        elif field["in"] == "content":
            content = value
        elif field["in"] == "filename":
            filename = value
        else:
            insert(body, key, value)
            has_file = key if field.get("type") == "file" else has_file
    has_body = operation["method"] != "GET"
    if "pagination" in operation:
        page = operation["pagination"]
        for name, value in [(page.get("sizeParam"), 1), (page["next"].get("page", {}).get("param"), page["next"].get("page", {}).get("start"))]:
            if name and has_body:
                insert(body, name, value)
            elif name:
                query.append([name, str(value)])
    for name, value in in_headers.items():
        headers[name] = json.dumps(value, separators=(",", ":")) if isinstance(value, dict) else str(value)
    base = operation.get("baseUrl", manifest["baseUrl"])
    case |= {"path": split_url(manifest, base).path.replace("{user}", "USER-1").replace("{", "").replace("}", "").rstrip("/") + path, "query": query}
    if headers:
        case["headers"] = headers
    kind = operation.get("bodyType", manifest.get("bodyType", "json"))
    if content is not None:
        case["content"] = content
    elif has_body and kind != "none" and (body or operation["method"] != "DELETE"):
        if kind == "form":
            case["form"] = [pair for name, value in body.items() for pair in form_pairs(name, value)]
        elif kind == "multipart":
            case["parts"] = [
                [name, (filename or "file") if name == has_file else None, v if isinstance(v, str) else compact(v)]
                for name, v in body.items()
            ]
        else:
            case["body"] = body
    return case


def server_path(spec, base_url, manifest):
    """The path of the server of the specification that is the one of `base_url`."""
    host = no_braces(split_url(manifest, base_url).netloc)
    hosts = []
    for server in spec.servers:
        # A path alone is the choice of the selection (`server`).
        parts = urllib.parse.urlsplit(server)
        if not parts.netloc or no_braces(parts.netloc) == host:
            return parts.path.rstrip("/")
        hosts.append(parts.netloc)
    raise Problem(f"the specification has the servers {hosts}, not `{host}`: give `server` in the `spec`")


def check_names(spec, found, operation, manifest, documented):
    """The constant parts, the pages and the required values of an operation."""
    _, item, raw = found
    parameters = spec.parameters(item, raw)
    mime, schema = spec.body(raw, operation.get("bodyType"))
    in_query = {name for where, name in parameters if where == "query"}
    given = {f.get("key", f["name"]).split(".")[0].split("[")[0] for f in operation["fields"]} | set(operation.get("body", {}))
    given |= set(operation.get("query", {})) | set(operation.get("headers", {})) | set(manifest.get("headers", {}))
    # The login gives these values.
    given |= {name for login in manifest["logins"] if login["type"] in ("query", "body") for name in login.get("values", {})}
    for name in operation.get("query", {}):
        if name not in in_query:
            raise Problem(f"no query parameter `{name}`")
    for name in operation.get("body", {}):
        spec.descend(schema, name)
    pagination = operation.get("pagination")
    if pagination:
        next_ = pagination["next"]
        kind = next(iter(next_))
        names = [pagination.get("sizeParam"), next_[kind].get("param") if isinstance(next_[kind], dict) else None]
        for name in filter(None, names):
            given.add(name)
            if operation["method"] == "GET":
                # `page[size]` is a part of the object `page`.
                name = name if name in in_query else name.split("[")[0]
                if name in documented:
                    continue
                if name not in in_query:
                    raise Problem(f"no query parameter `{name}` for the pages. Known here: {sorted(in_query)}")
                limit = [p.get("maximum") for p, _ in spec.parts(parameters[("query", name)][0]) if p.get("maximum")]
                if name == pagination.get("sizeParam") and limit and pagination["maxSize"] > float(limit[0]):
                    raise Problem(f"`{name}` has the maximum {limit[0]}")
            else:
                spec.descend(schema, name)
    missing = [n for (where, n), (_, need) in parameters.items() if need and where == "query" and n.split("[")[0] not in given]
    has_content = any(f["in"] == "content" for f in operation["fields"])
    if mime and not has_content and "json" in mime or mime and "form" in mime:
        missing += [name for name in spec.properties(schema)[1] if name not in given]
    if missing:
        raise Problem(f"these values are required: {', '.join(missing)}")
    reply = spec.response(raw)
    paths = [p for p in (operation.get("result"), pagination and pagination.get("more", "").lstrip("!")) if p]
    if pagination and pagination["next"].get("cursor"):
        paths.append(pagination["next"]["cursor"]["path"])
    if pagination and isinstance(pagination["next"].get("url"), str):
        paths.append(pagination["next"]["url"])
    if reply:
        for path in paths:
            # Some specifications omit the pages. The author gives these names, from the documentation.
            if path not in documented:
                spec.descend(reply, path)
        result = spec.descend(reply, operation.get("result", ""))[0]
        if pagination and result and spec.kinds(result) and "array" not in spec.kinds(result):
            raise Problem(f"the result `{operation.get('result', '')}` is not a list")


def make_operation(selection, specs, manifest, given):
    given = dict(given)
    (id_, call), *_ = given.items()
    del given[id_]
    match = re.match(r"^(?:(\d+|docs):)?([A-Z]+) (/\S*)$", str(call))
    if not match:
        raise Problem(f"operation `{id_}`: `{call}` is not `METHOD /path`")
    method, path = match[2], match[3]
    schemas = [spec for spec in specs if isinstance(spec, GraphQl)]
    specs = [spec for spec in specs if not isinstance(spec, GraphQl)]
    try:
        found = spec = None
        # `docs:` is an operation that only the documentation has. The specification has the others.
        candidates = [] if match[1] == "docs" else [specs[int(match[1])]] if match[1] else specs
        for spec in candidates:
            found = spec.find(method, path)
            if found:
                break
        if candidates and not found:
            text = path.strip("/").split("/")[0]
            near = [p for p in candidates[0].doc["paths"] if text in p][:20]
            raise Problem(f"`{method} {path}` is not in the specification. Near: {near}")
        base_url = given.get("baseUrl", manifest["baseUrl"])
        full = path
        if found:
            full = server_path(spec, base_url, manifest) + found[0]
        base_path = split_url(manifest, base_url).path.rstrip("/")
        if found:
            # `{user}` or a setting of `baseUrl` can be a parameter of the specification.
            size = len(base_path.split("/")) if base_path else 1
            if base_path and not below(full, base_path):
                raise Problem(f"`{full}` is not below `{base_url}`")
            full = "/" + "/".join(full.split("/")[size:])
        operation = {"id": id_, "name": given.pop("name"), "method": method, "path": full}
        fields, shapes = [], []
        for key, text in (given.pop("fields", None) or {}).items():
            # As the pages, a header can be in the documentation only.
            known = None if key in selection.get("documented", []) else found
            field, shape = make_field(spec if known else None, known, method, path, key, text, given.get("bodyType"))
            if field["in"] == "path" and field["name"] != key:
                operation["path"] = operation["path"].replace(f"{{{key}}}", f"{{{field['name']}}}")
            fields.append(field)
            shapes.append(shape)
        listed = given.pop("list", None)
        if listed is not None:
            given.setdefault("pagination", selection.get("pagination"))
            if listed is not True:
                given["result"] = listed
        unknown = set(given) - set(OPERATION)
        if unknown:
            raise Problem(f"unknown {', '.join(sorted(unknown))}")
        # The content type that the specification wants.
        mime = spec.body(found[2])[0] if found else None
        if mime and "bodyType" not in given and any(f["in"] == "body" for f in fields):
            kind = "form" if "urlencoded" in mime else "multipart" if "multipart" in mime else "json"
            if kind != manifest.get("bodyType", "json"):
                given["bodyType"] = kind
        operation |= {key: given[key] for key in OPERATION if key in given}
        operation["fields"] = fields
        if found:
            check_names(spec, found, operation, manifest, selection.get("documented", []))
        for schema in schemas:
            schema.check(operation)
        # The order of the keys in the files: the fields before the constant parts.
        order = ["id", "name", "method", "path", "baseUrl", "info", "fields", *OPERATION]
        operation = {key: operation[key] for key in dict.fromkeys(order) if key in operation}
        return operation, shapes
    except Problem as e:
        raise Problem(f"{id_}: {e}") from e


def check_trigger(specs, manifest, trigger):
    """The requests of a trigger, by their path and the names of their values."""
    requests = [trigger["poll"]["request"]] if "poll" in trigger else []
    register = trigger.get("webhook", {}).get("register", {})
    requests += [register[key] for key in ("find", "create", "update", "remove") if key in register]
    for request in requests if all(isinstance(spec, Spec) for spec in specs) and specs else []:
        base = split_url(manifest, manifest["baseUrl"]).path.rstrip("/")
        for spec in specs:
            path = (base + request["path"]).removeprefix(server_path(spec, manifest["baseUrl"], manifest))
            found = spec.find(request["method"], path)
            # As for an operation, a fixed part of `baseUrl` can be a parameter.
            for known in spec.doc["paths"] if not found and base else []:
                rest = no_braces("/" + "/".join(known.split("/")[len(base.split("/")) :]))
                if below(known, base) and rest == no_braces(request["path"]):
                    found = found or spec.find(request["method"], known)
            if found:
                break
        if not found:
            raise Problem(f"{trigger['id']}: `{request['method']} {path}` is not in the specification")
        for name in request.get("query", {}):
            if name.split("[")[0] not in {n.split("[")[0] for _, n in spec.parameters(*found[1:])}:
                raise Problem(f"{trigger['id']}: no query parameter `{name}`")
        for name in request.get("body", {}):
            spec.descend(spec.body(found[2])[1], name)


def make(selection, specs):
    """The Manifest and the test cases of a selection."""
    unknown = set(selection) - set(TOP) - {"spec", "documented", "pagination", "operations", "triggers"}
    if unknown:
        raise Problem(f"unknown {', '.join(sorted(unknown))}")
    entries = selection.get("spec", [])
    entries = entries if isinstance(entries, list) else [entries]
    source = [{"url": e["url"], "license": e["license"]} for e in entries] + selection.get("source", [])
    if not source:
        raise Problem("give a `spec` or a `source`")
    manifest = {"format": 1, **{key: selection[key] for key in TOP if key in selection}, "source": source}
    operations, cases = [], []
    for given in selection["operations"]:
        operation, shapes = make_operation(selection, specs, manifest, given)
        operations.append(operation)
        cases.append(make_case(manifest, operation, shapes))
    manifest["operations"] = operations
    if "triggers" in selection:
        for trigger in selection["triggers"]:
            check_trigger(specs, manifest, trigger)
        manifest["triggers"] = selection["triggers"]
    return manifest, cases


def dump(value, indent=0, width=140):
    """JSON with the short objects on one line."""
    line = json.dumps(value, ensure_ascii=False)
    if not isinstance(value, (dict, list)) or not value or len(line) + indent <= width and indent > 0:
        return line
    pad = " " * (indent + 2)
    if isinstance(value, dict):
        items = [f"{json.dumps(k, ensure_ascii=False)}: {dump(v, indent + 2, width)}" for k, v in value.items()]
    else:
        items = [dump(v, indent + 2, width) for v in value]
    opening, closing = "{}" if isinstance(value, dict) else "[]"
    return f"{opening}\n{pad}" + f",\n{pad}".join(items) + f"\n{' ' * indent}{closing}"


# ---- The commands


def selection_ids():
    return sorted(p.stem for p in (CATALOG / "selections").glob("*.yaml"))


def read_selection(id_):
    selection = yaml.safe_load((CATALOG / "selections" / f"{id_}.yaml").read_text(encoding="utf-8"))
    if selection.get("id") != id_:
        raise Problem(f"the `id` is not `{id_}`")
    return selection


def generate(ids, write):
    lock_path = CATALOG / "selections" / "specs.json"
    locks = json.loads(lock_path.read_text()) if lock_path.exists() else {}
    failed = False
    for id_ in ids or selection_ids():
        try:
            selection, lock = read_selection(id_), []
            manifest, cases = make(selection, specs_of(selection, lock))
        except (Problem, OSError, KeyError) as e:
            print(f"{id_}: {type(e).__name__ if not isinstance(e, Problem) else 'error'}: {e}", file=sys.stderr)
            failed = True
            continue
        files = {CATALOG / f"{id_}.json": dump(manifest) + "\n", CATALOG / "cases" / f"{id_}.json": dump(cases) + "\n"}
        for old, new in zip(locks.get(id_, []), lock):
            if old["sha256"] != new["sha256"]:
                print(f"{id_}: the specification changed since {old['date']}: {new['url']}")
        if write:
            for path, text in files.items():
                path.write_text(text, encoding="utf-8")
            # The same document keeps its date.
            if [e["sha256"] for e in locks.get(id_, [])] != [e["sha256"] for e in lock]:
                locks[id_] = lock
            locks = {key: value for key, value in locks.items() if value}
            lock_path.write_text(json.dumps(locks, indent=1, sort_keys=True) + "\n")
        elif stale := [p.name for p, text in files.items() if not p.exists() or p.read_text(encoding="utf-8") != text]:
            print(f"{id_}: not the same as the files: {', '.join(stale)}", file=sys.stderr)
            failed = True
            continue
        by = "specification" if lock else "documentation"
        print(f"{id_}: {len(cases)} operations, {len(manifest.get('triggers', []))} triggers ({by})")
    return 1 if failed else 0


def look(source, text):
    path = Path(source)
    if path.exists():
        specs = [Spec(read_document(path))]
    else:
        specs = specs_of(read_selection(source))
    for spec in specs:
        print(f"# {spec.version} {spec.servers}")
        for name, item in spec.doc["paths"].items():
            item = resolve(spec.doc, item)
            for method in METHODS:
                if method not in item or (text and not re.search(text, f"{method.upper()} {name}")):
                    continue
                operation = item[method]
                print(f"{method.upper()} {name}  # {operation.get('summary') or ''}")
                if not text:
                    continue
                names = []
                for (where, key), (schema, need) in spec.parameters(item, operation).items():
                    more = "=" + "|".join(spec.options(schema)[:4]) if spec.options(schema) else ""
                    names.append(f"{key}{'*' * need}:{'|'.join(sorted(spec.kinds(schema)))}{more}{'@' + where if where != 'query' else ''}")
                print(f"    {', '.join(names)}")
                mime, schema = spec.body(operation)
                if mime:
                    known, required, free = spec.properties(schema)
                    fields = [f"{k}{'*' * (k in required)}:{'|'.join(sorted(spec.kinds(v)))}" for k, v in known.items()]
                    print(f"    body {mime}{' (open)' * free}: {', '.join(fields) or sorted(spec.kinds(schema))}")
                reply = spec.response(operation)
                if reply is not None:
                    print(f"    -> {sorted(spec.kinds(reply))} {', '.join(spec.properties(reply)[0])[:300]}")


LOGINS = {
    "none": "-", "session": "password",
    "bearer": "token", "path": "token", "header": "key", "query": "key", "body": "key", "jwt": "key", "aws": "AWS access key", "basic": "user and password",
    "oauth2": "OAuth2", "client": "OAuth2 client",
}  # fmt: skip


def table():
    lines = []
    count = 0
    lock = json.loads((CATALOG / "selections" / "specs.json").read_text())
    for id_ in selection_ids():
        manifest = json.loads((CATALOG / f"{id_}.json").read_text(encoding="utf-8"))
        count += len(manifest["operations"])
        operations = ", ".join(f"`{o['id']}`" for o in manifest["operations"])
        triggers = ", ".join(f"`{t['id']}`" for t in manifest.get("triggers", [])) or "-"
        logins = ", ".join(LOGINS[login["type"]] for login in manifest["logins"])
        checked = f"specification, {lock[id_][0]['date']}" if id_ in lock else "documentation"
        lines.append(f"| {manifest['name']} | `{id_}` | {logins} | {operations} | {triggers} | {checked} |")
    text = TABLE.read_text(encoding="utf-8")
    start, end = "<!-- generated: connector_gen.py table -->\n", "<!-- end -->"
    head, _, tail = text.partition(start)
    body = [
        f"{len(lines)} services, {count} Operations.\n",
        "| Service | Id | Login | Operations | Triggers | Checked against |",
        "|---|---|---|---|---|---|",
        *lines,
    ]
    TABLE.write_text(head + start + "\n".join(body) + "\n" + end + tail.partition(end)[2], encoding="utf-8")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=["look", "generate", "check", "table"])
    parser.add_argument("args", nargs="*")
    options = parser.parse_args(argv)
    if options.command == "look":
        try:
            return look(options.args[0], options.args[1] if len(options.args) > 1 else None)
        except Problem as e:
            sys.exit(f"error: {e}")
    if options.command == "table":
        return table()
    return generate(options.args, options.command == "generate")


if __name__ == "__main__":
    sys.exit(main())
