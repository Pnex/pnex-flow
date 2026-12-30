"""Bugs of the Node-RED server that Node-RED 5.0.12 still has, tested on the real server.

The number in each name is the issue of `node-red/node-red`. The record is
`docs/journal/2026-12-30-upstream-issues.md`.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

ROUTE = [
    {"id": "a", "type": "tab"},
    {"id": "b", "z": "a", "type": "http in", "url": "/foo/:x", "method": "patch", "wires": [["c"]]},
    {"id": "c", "z": "a", "type": "http response", "wires": []},
]


def test_5356_node_cors_answers_the_preflight_of_a_node_route(tmp_path):
    settings = {"httpNodeCors": {"origin": "http://o", "methods": "GET,PATCH"},
                "httpAdminCors": {"origin": "*", "methods": "GET,PUT,POST,DELETE"}}
    preflight = {"Origin": "http://o", "Access-Control-Request-Method": "PATCH"}
    with RedServer(tmp_path, settings, ROUTE) as server:
        node = server.request("OPTIONS", "/foo/1", headers=preflight)
        assert node.headers["access-control-allow-methods"] == "GET,PATCH"
        assert node.headers["access-control-allow-origin"] == "http://o"
        admin = server.request("OPTIONS", "/flows", headers=preflight)
        assert admin.headers["access-control-allow-methods"] == "GET,PUT,POST,DELETE"


def test_4343_an_invalid_url_parameter_gives_no_stack(tmp_path):
    with RedServer(tmp_path, flows=ROUTE) as server:
        response = server.request("PATCH", "/foo/%E0%A4%A")
        assert response.status == 200 and b"Error" not in response.body


def test_6142_blank_credentials_are_not_saved(tmp_path):
    def saved(user):
        request = {"id": "d", "z": "a", "type": "http request", "method": "GET", "url": "http://x",
                   "credentials": {"user": user, "password": ""}, "wires": [[]]}
        assert server.post("/flows", ROUTE + [request]).status == 204
        return json.loads(path.read_text()) if path.exists() else {}

    path = tmp_path / "flows_cred.json"
    # Without a key the file is plain text.
    with RedServer(tmp_path, flows=ROUTE, config={"credentialSecret": False}) as server:
        assert saved("") == {}
        assert saved("fred") == {"d": {"user": "fred"}}
        assert saved("") == {}
