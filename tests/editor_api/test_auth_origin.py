"""Ported specs for the origin check of the admin API (`auth/origin.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/origin_spec.js` (v5.0.12).
The upstream spec calls `isOriginAllowed` with stub requests. Here each test sends `POST /nodes` to
the real server: the origin check answers 403, and the handler of the route 400.
"""

import pytest

from tests.editor_api import CORS_FUNCTION, RedServer

pytestmark = pytest.mark.timeout(60)

HOST = 'localhost:1880'
OTHER = 'http://other.example'


def _allowed(server, origin=None, host=HOST, **headers):
    headers = {k.replace('_', '-'): v for k, v in headers.items()}
    if origin:
        headers['Origin'] = origin
    status = server.post('/nodes', {}, {'Host': host, **headers}).status
    assert status in (400, 403)
    return status == 400


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('origin')) as srv:
        yield srv


@pytest.fixture
def cors(tmp_path):
    """Whether a server with this `httpAdminCors` allows a request."""
    def check(cors, origin=OTHER):
        with RedServer(tmp_path, settings={"httpAdminCors": cors}) as srv:
            return _allowed(srv, origin)
    return check


@pytest.mark.describe('api/auth/origin')
class TestAuthOrigin:

    @pytest.mark.describe('isOriginAllowed')
    class TestIsOriginAllowed:

        @pytest.mark.it('allows requests without an Origin header')
        def test_no_origin(self, server):
            assert _allowed(server)

        @pytest.mark.it('allows origin matching Host')
        def test_host(self, server):
            assert _allowed(server, 'http://localhost:1880')

        @pytest.mark.it('matches Host case-insensitively')
        def test_host_case(self, server):
            assert _allowed(server, 'http://localhost:1880', host='LocalHost:1880')

        @pytest.mark.it('rejects origin not matching Host')
        def test_other_host(self, server):
            assert not _allowed(server, 'http://evil.example')

        @pytest.mark.it('rejects origin on a different port')
        def test_other_port(self, server):
            assert not _allowed(server, 'http://localhost:1881')

        @pytest.mark.it('rejects opaque "null" origin')
        def test_null(self, server):
            assert not _allowed(server, 'null')

        @pytest.mark.it('handles null settings')
        def test_null_settings(self, server):
            # The `[web]` table of this server is empty.
            assert not _allowed(server, 'http://evil.example')

        @pytest.mark.describe('X-Forwarded-Host')
        class TestXForwardedHost:

            @pytest.mark.it('allows origin matching X-Forwarded-Host')
            def test_match(self, server):
                assert _allowed(server, 'https://public.example:8443', X_Forwarded_Host='public.example:8443')

            @pytest.mark.it('allows origin matching any entry in a list')
            def test_list(self, server):
                assert _allowed(server, 'https://public.example', X_Forwarded_Host='proxy.example, public.example')

            @pytest.mark.it('rejects origin not matching X-Forwarded-Host')
            def test_no_match(self, server):
                assert not _allowed(server, 'https://evil.example', X_Forwarded_Host='public.example')

        @pytest.mark.describe('Forwarded')
        class TestForwarded:

            @pytest.mark.it('allows origin matching unquoted host=')
            def test_unquoted(self, server):
                assert _allowed(server, 'https://public.example:8443',
                                Forwarded='for=192.0.2.60;proto=https;host=public.example:8443')

            @pytest.mark.it('allows origin matching quoted host= in a later element')
            def test_quoted(self, server):
                assert _allowed(server, 'https://public.example:8443',
                                Forwarded='for=10.0.0.1, for=192.0.2.60;Host="public.example:8443"')

            @pytest.mark.it('rejects origin not matching host=')
            def test_no_match(self, server):
                assert not _allowed(server, 'https://evil.example', Forwarded='host=public.example')

            @pytest.mark.it('ignores elements without a host=')
            def test_no_host(self, server):
                assert not _allowed(server, 'https://evil.example', Forwarded='for=evil.example;proto=https')

        @pytest.mark.describe('httpAdminCors')
        class TestHttpAdminCors:

            @pytest.mark.it('allows any origin when httpAdminCors has no origin set')
            def test_no_origin(self, cors):
                assert cors({})

            @pytest.mark.it('allows any origin when origin is "*"')
            def test_any(self, cors):
                assert cors({"origin": "*"})

            @pytest.mark.it('allows any origin when origin is true')
            def test_true(self, cors):
                assert cors({"origin": True})

            @pytest.mark.it('rejects cross origins when origin is false')
            def test_false(self, cors):
                assert not cors({"origin": False})

            @pytest.mark.it('allows matching string origin')
            def test_string(self, cors):
                assert cors({"origin": OTHER})

            @pytest.mark.it('rejects non-matching string origin')
            def test_other_string(self, cors):
                assert not cors({"origin": "http://trusted.example"})

            @pytest.mark.it('allows origin matching an entry in an array')
            def test_array(self, cors):
                # The second entry of upstream is a RegExp.
                assert cors({"origin": ["http://trusted.example", OTHER]})

            @pytest.mark.skip(reason=CORS_FUNCTION)
            @pytest.mark.it('allows origin matching a RegExp')
            def test_regexp(self):
                pass

            @pytest.mark.it('allows opaque "null" origin when permitted')
            def test_null(self, cors):
                assert cors({"origin": "null"}, 'null')

            @pytest.mark.skip(reason=CORS_FUNCTION)
            @pytest.mark.it('uses the result of an origin function')
            def test_function(self):
                pass

            @pytest.mark.skip(reason=CORS_FUNCTION)
            @pytest.mark.it('rejects the promise if the origin function returns an error')
            def test_function_error(self):
                pass

            @pytest.mark.it('does not consult httpAdminCors when origin matches Host')
            def test_host_first(self, cors):
                # Upstream gives a function that fails: here the setting refuses every other origin.
                assert cors({"origin": False}, 'http://localhost:1880')
