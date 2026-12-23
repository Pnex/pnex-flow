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
            "request": {"$ref": "Event"}, "response": {"$ref": "Event"}}}}},
    }  # fmt: skip
    spec = gen.Spec(discovery)
    _, item, operation = spec.find("POST", "/calendars/{calendarId}/events")
    assert spec.servers == ["https://www.example.com/x/v3"]
    assert "summary" in spec.properties(spec.body(operation)[1])[0]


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
