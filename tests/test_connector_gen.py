"""The generator of the Connector catalog (scripts/connector_gen.py). No test uses the network."""

import copy
import importlib.util
import json
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(__file__).parent / "data" / "connector_gen"
SPEC = importlib.util.spec_from_file_location("connector_gen", ROOT / "scripts" / "connector_gen.py")
gen = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gen)


@pytest.fixture
def selection():
    return yaml.safe_load((DATA / "selection.yaml").read_text())


def make(selection):
    return gen.make(selection, [gen.Spec(gen.read_document(DATA / "spec.yaml"))])


def test_the_output_is_the_golden_file(selection):
    manifest, cases = make(selection)
    assert gen.dump(manifest) + "\n" == (DATA / "manifest.json").read_text()
    assert gen.dump(cases) + "\n" == (DATA / "cases.json").read_text()


def test_the_output_is_always_the_same(selection):
    first = [gen.dump(part) for part in make(selection)]
    assert first == [gen.dump(part) for part in make(selection)]


def test_the_types_of_yaml_do_not_change_a_text():
    spec = gen.Spec(gen.read_document(DATA / "spec.yaml"))
    _, item, operation = spec.find("GET", "/shelves/{any}/books")
    assert spec.options(spec.parameters(item, operation)[("query", "state")][0]) == ["new", "on"]


@pytest.mark.parametrize(
    "operation, key, value, wanted",
    [
        (0, "book.list", "GET /shelfs/{shelf-id}/books", "is not in the specification"),
        (0, "book.list", "PATCH /shelves/{shelf-id}/books", "is not in the specification"),
        (0, "book.list", "/shelves", "is not `METHOD /path`"),
        (0, "fields", {"shelf-id": "Shelf", "color": "Color"}, "`color` is unknown"),
        (0, "fields", {"shelf-id": "Shelf", "state": {"label": "State", "options": ["old"]}}, "the options are"),
        (0, "list", "data.pages", "`data.pages` is not in the specification"),
        (0, "pagination", {"next": {"page": {"param": "page", "start": 1}}, "sizeParam": "per_page", "maxSize": 51}, "maximum 50"),
        (0, "pagination", {"next": {"cursor": {"param": "after", "path": "more"}}}, "no query parameter `after`"),
        (1, "fields", {"shelf-id": "Shelf"}, "these values are required: title"),
        (1, "fields", {"shelf-id": "Shelf", "title": "T", "author.age": "Age"}, "`author.age` is not in the specification"),
        (1, "fields", {"shelf-id": "Shelf", "title": "T <number>"}, "the specification has ['string']"),
        (1, "fields", {"shelf-id": "Shelf", "title": {"label": "T", "colour": 1}}, "unknown or missing colour"),
        (1, "body", {"nothing": 1}, "`nothing` is not in the specification"),
        (1, "colour", "red", "unknown colour"),
        (2, "fields", {"size": "Size"}, "these values are required: image"),
    ],
)  # fmt: skip
def test_a_selection_that_is_not_in_the_specification_is_refused(selection, operation, key, value, wanted):
    selection["operations"][operation][key] = value
    with pytest.raises(gen.Problem) as error:
        make(selection)
    assert wanted in str(error.value)


def test_a_bad_top_and_a_bad_trigger_are_refused(selection):
    for change, wanted in [
        (lambda s: s.update(colour=1), "unknown colour"),
        (lambda s: s.update(baseUrl="https://api.example.org/v1"), "the specification has the servers"),
        (lambda s: s.update(baseUrl="https://api.example.com/v2"), "is not below"),
        (lambda s: s["triggers"][0]["poll"]["request"].update(path="/book"), "is not in the specification"),
        (lambda s: s["triggers"][0]["poll"]["request"].update(query={"since": "x"}), "no query parameter `since`"),
    ]:
        wrong = copy.deepcopy(selection)
        change(wrong)
        with pytest.raises(gen.Problem) as error:
            make(wrong)
        assert wanted in str(error.value)
    del selection["spec"]
    with pytest.raises(gen.Problem, match="give a `spec` or a `source`"):
        gen.make(selection, [])


def test_a_document_that_is_not_a_specification_is_refused(tmp_path):
    for text in ["{", "a: [", "paths: 1", "[]"]:
        path = tmp_path / "spec"
        path.write_text(text)
        with pytest.raises(gen.Problem):
            gen.Spec(gen.read_document(path))
    path.write_text('<!DOCTYPE html><script>x = {"a": {"info": {"b": 1}, "paths": {}, "openapi":"3.1.0"}}</script>')
    assert gen.read_document(path) == {"info": {"b": 1}, "paths": {}, "openapi": "3.1.0"}
    path.write_text("<!DOCTYPE html><p>{}</p>")
    with pytest.raises(gen.Problem, match="no OpenAPI document"):
        gen.read_document(path)
    loop = {"paths": {}, "a": {"$ref": "#/a"}}
    with pytest.raises(gen.Problem, match="too many references"):
        gen.resolve(loop, loop["a"])
    with pytest.raises(gen.Problem, match="not in the document"):
        gen.resolve({}, {"$ref": "https://evil.example/x.yaml#/a"})


def test_swagger_2_and_google_discovery_are_read():
    swagger = {
        "swagger": "2.0", "info": {}, "host": "api.example.com", "basePath": "/v1",
        "paths": {"/files": {"post": {"consumes": ["multipart/form-data"], "parameters": [
            {"name": "file", "in": "formData", "type": "file", "required": True},
            {"name": "kind", "in": "query", "type": "string", "enum": ["a", "b"], "required": True}]}}},
    }  # fmt: skip
    spec = gen.Spec(swagger)
    _, item, operation = spec.find("POST", "/files")
    assert spec.servers == ["https://api.example.com/v1"]
    assert spec.body(operation)[0] == "multipart/form-data"
    assert spec.kinds(spec.properties(spec.body(operation)[1])[0]["file"]) == {"binary"}
    assert spec.parameters(item, operation)[("query", "kind")][1] is True

    discovery = {
        "discoveryVersion": "v1", "version": "v3", "revision": "1", "rootUrl": "https://www.example.com/", "servicePath": "x/v3/",
        "schemas": {"Event": {"type": "object", "properties": {"summary": {"type": "string"}}}},
        "resources": {"events": {"methods": {"insert": {"id": "events.insert", "path": "calendars/{calendarId}/events",
            "httpMethod": "POST", "parameters": {"calendarId": {"type": "string", "location": "path", "required": True}},
            "request": {"$ref": "Event"}, "response": {"$ref": "Event"},
            "mediaUpload": {"protocols": {"simple": {"path": "/upload/x/v3/events"}}}}}}},
    }  # fmt: skip
    spec = gen.Spec(discovery)
    _, item, operation = spec.find("POST", "/x/v3/calendars/{calendarId}/events")
    assert spec.servers == ["https://www.example.com"]
    assert spec.body(spec.find("POST", "/upload/x/v3/events")[2])[0] == "*/*"
    assert "summary" in spec.properties(spec.body(operation)[1])[0]

    # `{+name}` is the same path for two methods.
    methods = {
        kind: {"id": f"{kind}.get", "path": "v1/{+name}", "flatPath": f"v1/{kind}/{{{kind}Id}}", "httpMethod": "GET",
            "parameters": {"name": {"type": "string", "location": "path", "required": True}, kind: {"type": "string", "location": "query"}}}
        for kind in ("shops", "people")
    }  # fmt: skip
    spec = gen.Spec({**discovery, "servicePath": "", "resources": {"all": {"methods": methods}}})
    for kind in methods:
        _, item, operation = spec.find("GET", f"/v1/{kind}/{{{kind}Id}}")
        assert set(spec.parameters(item, operation)) == {("path", f"{kind}Id"), ("query", kind)}


GRAPHQL = """
type Query { items(first: Int, after: String, filter: Filter): Items }
type Mutation { make(input: MakeInput!): Made }
type Items { nodes: [Item!]! pageInfo: Page! }
type Page { hasNextPage: Boolean! endCursor: String }
type Item { id: ID! title: String }
type Made { item: Item errors: [String!]! }
input Filter { title: String }
input MakeInput { title: String! count: Int tags: [String!] }
"""


@pytest.mark.parametrize("mime, works", [("multipart/form-data", True), ("application/json", False)])
def test_one_value_of_a_list_is_a_text_in_a_form_only(mime, works):
    schema = {"type": "object", "properties": {"to": {"type": "array", "items": {"type": "string"}}}}
    operation = {"requestBody": {"content": {mime: {"schema": schema}}}}
    spec = gen.Spec({"openapi": "3.0.0", "paths": {"/m": {"post": operation}}})
    found = spec.find("POST", "/m")
    if works:
        assert gen.make_field(spec, found, "POST", "/m", "to", "To <string>", None)[0]["in"] == "body"
    else:
        with pytest.raises(gen.Problem, match="`string`, but"):
            gen.make_field(spec, found, "POST", "/m", "to", "To <string>", None)


def test_an_object_in_the_query_gives_its_properties():
    schema = {"type": "object", "properties": {"q": {"type": "string"}, "id": {"type": "number"}}, "required": ["q"]}
    parameter = {"name": "filter", "in": "query", "required": True, "schema": schema}
    wanted = {("query", "q"): True, ("query", "id"): False}
    for extra, names in [({}, wanted), ({"style": "deepObject"}, {("query", "filter"): True})]:
        spec = gen.Spec({"openapi": "3.0.0", "paths": {"/m": {"get": {"parameters": [parameter | extra]}}}})
        found = spec.parameters(*spec.find("GET", "/m")[1:])
        assert {name: required for name, (_, required) in found.items()} == names


def test_a_value_of_the_response_only_is_not_required():
    schema = {"properties": {"id": {"type": "string", "readOnly": True}, "a": {}}, "required": ["id", "a"]}
    assert gen.Spec({"openapi": "3.0.0", "paths": {}}).properties(schema)[1] == {"a"}


@pytest.mark.parametrize("kind, works", [("query", True), ("header", False)])
def test_a_value_of_the_login_is_not_a_missing_value(selection, kind, works):
    doc = gen.read_document(DATA / "spec.yaml")
    listing = doc["paths"]["/shelves/{shelf-id}/books"]["get"]
    listing.setdefault("parameters", []).append({"name": "key", "in": "query", "required": True, "schema": {"type": "string"}})
    selection["logins"] = [{"type": kind, "label": "Key", "values": {"key": "{token}"}}]
    if works:
        gen.make(selection, [gen.Spec(doc)])
    else:
        with pytest.raises(gen.Problem, match="required: key"):
            gen.make(selection, [gen.Spec(doc)])


def test_the_author_can_give_a_page_parameter_of_the_documentation(selection):
    spec = gen.Spec(gen.read_document(DATA / "spec.yaml"))
    selection["operations"][0]["pagination"] = {"next": {"offset": {"param": "skip"}}, "sizeParam": "per_page", "maxSize": 50}
    with pytest.raises(gen.Problem, match="no query parameter `skip`"):
        gen.make(copy.deepcopy(selection), [spec])
    selection["documented"] = ["skip"]
    gen.make(selection, [spec])


def test_a_graphql_query_is_compared_with_the_schema():
    schema = gen.GraphQl(GRAPHQL)
    make_query = "mutation($input: MakeInput!) { make(input: $input) { item { id } errors } }"
    selection = {
        "id": "g", "name": "G", "source": [{"url": "https://example.com", "license": "MIT"}], "hosts": ["example.com"],
        "baseUrl": "https://example.com", "logins": [{"type": "bearer", "label": "T"}],
        "operations": [
            {"item.make": "POST /graphql", "name": "Make", "body": {"query": make_query}, "result": "data.make.item",
             "errorList": "data.make.errors",
             "fields": {"variables.input.title": "Title*", "variables.input.count": "Count <number>"}},
            {"item.list": "POST /graphql", "name": "List", "list": "data.items.nodes",
             "body": {"query": "query($first: Int, $after: String) { items(first: $first, after: $after)"
                               " { nodes { id } pageInfo { hasNextPage endCursor } } }"},
             "pagination": {"next": {"cursor": {"param": "variables.after", "path": "data.items.pageInfo.endCursor"}},
                            "more": "data.items.pageInfo.hasNextPage", "sizeParam": "variables.first", "maxSize": 100}},
        ],
    }  # fmt: skip
    manifest, _ = gen.make(selection, [schema])
    assert manifest["operations"][0]["fields"][0]["key"] == "variables.input.title"
    for change, wanted in [
        (lambda o: o[0]["body"].update(query=make_query.replace("id", "color")), "Cannot query field 'color'"),
        (lambda o: o[0]["body"].update(query="mutation {"), "Syntax Error"),
        (lambda o: o[0].update(fields={"variables.input.count": "Count <number>"}), "no value: input.title"),
        (lambda o: o[0]["fields"].update({"variables.input.title": "Title"}), "`variables.input.title` is required"),
        (lambda o: o[0]["fields"].update({"variables.input.count": "Count"}), "has the type `number`"),
        (lambda o: o[0]["fields"].update({"variables.input.color": "Color"}), "is not in the schema"),
        (lambda o: o[0]["fields"].update({"variables.color": "Color"}), "is not a variable"),
        (lambda o: o[0].update(result="data.make.color"), "is not in the query"),
        (lambda o: o[1]["pagination"].update(more="data.items.more"), "is not in the query"),
    ]:
        wrong = copy.deepcopy(selection)
        change(wrong["operations"])
        with pytest.raises(gen.Problem) as error:
            gen.make(wrong, [schema])
        assert wanted in str(error.value)
    with pytest.raises(gen.Problem, match="not a GraphQL schema"):
        gen.GraphQl("type {")


def test_each_selection_of_the_catalog_has_its_files():
    ids = gen.selection_ids()
    names = {p.stem for p in gen.CATALOG.glob("*.json")}
    assert names == set(ids) == {p.stem for p in (gen.CATALOG / "cases").glob("*.json")}
    locks = json.loads((gen.CATALOG / "selections" / "specs.json").read_text())
    table = gen.TABLE.read_text()
    for id_ in ids:
        selection = gen.read_selection(id_)
        assert f"| `{id_}` |" in table
        # The other ones need the network: `connector_gen.py check`.
        assert ("spec" in selection) == (id_ in locks)
        if "spec" not in selection:
            manifest, cases = gen.make(selection, [])
            assert gen.dump(manifest) + "\n" == (gen.CATALOG / f"{id_}.json").read_text()
            assert gen.dump(cases) + "\n" == (gen.CATALOG / "cases" / f"{id_}.json").read_text()


def test_a_specification_in_many_files_is_one_document():
    files = {
        "https://example.com/api/main.json": {
            "openapi": "3.0.0",
            "paths": {"/a": {"$ref": "sub/a.json#/item"}, "/b": {"get": {"responses": {"$ref": "#/common"}}}},
            "common": {"200": {}},
        },
        "https://example.com/api/sub/a.json": {
            "item": {"get": {"parameters": [{"$ref": "#/size"}, {"$ref": "../main.json#/common"}]}},
            "size": {"name": "size", "in": "query", "schema": {"$ref": "b.json"}},
        },
        "https://example.com/api/sub/b.json": {"type": "integer"},
    }
    doc = gen.bundle("https://example.com/api/main.json", lambda url: json.dumps(files[url]).encode())
    spec = gen.Spec(doc)
    _, item, operation = spec.find("GET", "/a")
    assert item["get"]["parameters"][1] == {"$ref": "#/common"}
    operation["parameters"].pop()
    schema, _ = spec.parameters(item, operation)[("query", "size")]
    assert spec.kinds(schema) == {"number"}
    files["https://example.com/api/sub/b.json"] = {"$ref": "https://evil.example/x.json"}
    with pytest.raises(gen.Problem, match="another server"):
        gen.bundle("https://example.com/api/main.json", lambda url: json.dumps(files[url]).encode())


def test_an_operation_of_the_documentation_does_not_use_the_specification():
    selection = {
        "id": "example", "name": "Example", "hosts": ["api.example.com"], "baseUrl": "https://api.example.com",
        "logins": [{"type": "none", "label": "No login"}], "spec": [{"url": "https://example.com/a.json", "license": "MIT"}],
        "source": [{"url": "https://example.com/docs", "license": "MIT"}],
        "operations": [{"item.list": "docs:GET /items", "name": "List", "fields": {"size": "Size <number>"}}],
    }
    spec = gen.Spec({"openapi": "3.0.0", "servers": [{"url": "https://api.example.com"}], "paths": {}})
    manifest, _ = gen.make(json.loads(json.dumps(selection)), [spec])
    assert manifest["operations"][0]["fields"] == [{"name": "size", "label": "Size", "in": "query", "type": "number"}]
    selection["operations"][0]["item.list"] = "GET /items"
    with pytest.raises(gen.Problem):
        gen.make(selection, [spec])


def test_a_query_parameter_that_is_json_is_not_exploded():
    schema = {"type": "object", "properties": {"start": {"type": "string"}}}
    spec = gen.Spec({"openapi": "3.0.0", "paths": {}})
    exploded = {"parameters": [{"name": "dates", "in": "query", "schema": schema}]}
    assert list(spec.parameters({}, exploded)) == [("query", "start")]
    text = {"parameters": [{"name": "dates", "in": "query", "content": {"application/json": {"schema": schema}}}]}
    assert list(spec.parameters({}, text)) == [("query", "dates")]
