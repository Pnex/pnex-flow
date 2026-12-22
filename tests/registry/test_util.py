"""Ported spec of the registry utilities (`@node-red/registry/lib/util.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/util_spec.js` (v5.0.12).
`checkModuleAllowed` is `crates/core/src/runtime/registry/util.rs`. The runtime applies the
`externalModules.palette.allowList` and `denyList` settings with it to the node modules other
than `node-red` (`RegistryBuilder::with_palette_lists`).
"""

import pytest

from tests import *
from tests.registry import NPM

_NODE_API = ("`createNodeApi` builds the `RED` object that a JavaScript node module gets when it is "
             "`require`d: it needs the Node.js module loader, and PNeX Flow node types are Rust, linked at "
             "build time (D5)")


def check_list(module, version, allow_list, deny_list):
    return pnex_flow.registry_check_module_allowed(module, version, allow_list, deny_list)


@pytest.mark.describe('red/nodes/registry/util')
class TestRegistryUtil:

    @pytest.mark.describe('createNodeApi')
    class TestCreateNodeApi:

        @pytest.mark.skip(reason=_NODE_API)
        @pytest.mark.it('builds node-specific view of runtime api')
        def test_builds_node_specific_view_of_runtime_api(self):
            pass

    @pytest.mark.describe('checkModuleAllowed')
    class TestCheckModuleAllowed:

        @pytest.mark.it('allows module with no allow/deny list provided')
        def test_allows_module_with_no_allow_deny_list_provided(self):
            assert check_list("abc", "1.2.3", [], []) is True

        @pytest.mark.it('defaults allow to * when only deny list is provided')
        def test_defaults_allow_to_when_only_deny_list_is_provided(self):
            assert check_list("abc", "1.2.3", ["*"], ["def"]) is True
            assert check_list("def", "1.2.3", ["*"], ["def"]) is False

        @pytest.mark.it('uses most specific matching rule')
        def test_uses_most_specific_matching_rule(self):
            assert check_list("abc", "1.2.3", ["ab*"], ["a*"]) is True
            assert check_list("def", "1.2.3", ["d*"], ["de*"]) is False

        @pytest.mark.it('checks version string using semver rules')
        def test_checks_version_string_using_semver_rules(self):
            # Deny
            assert check_list("abc", "1.2.3", ["abc@1.2.2"], ["*"]) is False
            assert check_list("abc", "1.2.3", ["abc@1.2.4"], ["*"]) is False
            assert check_list("abc", "1.2.3", ["abc@>1.2.3"], ["*"]) is False
            assert check_list("abc", "1.2.3", ["abc@>=1.2.3"], ["abc"]) is False
            assert check_list("node-red-contrib-foo", "1.2.3", ["*"], ["*contrib*"]) is False
            # Allow
            assert check_list("abc", "1.2.3", ["abc@1.2.3"], ["*"]) is True
            assert check_list("abc", "1.2.3", ["abc@<1.2.4"], ["*"]) is True
            assert check_list("abc", "1.2.3", ["abc"], ["abc@>1.2.3"]) is True
            assert check_list("abc", "1.2.3", ["abc"], ["abc@<1.2.3||>1.2.3"]) is True
            assert check_list("node-red-contrib-foo", "1.2.3", ["*contrib*"], ["*"]) is True

    @pytest.mark.describe('isValidVersionSpec')
    class TestIsValidVersionSpec:

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('accepts semver versions, ranges and dist-tags')
        def test_spec_1(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects specs that install a different package')
        def test_spec_2(self):
            pass
