"""Ported specs for the default files of a new project (`projects/defaultFileSet.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
defaultFileSet_spec.js` (v5.0.12). The tests drive `pnex_flow.storage_default_file`.
"""

import json
import re

import pytest

from tests import *


@pytest.mark.describe('storage/localfilesystem/projects/defaultFileSet')
class TestDefaultFileSet:

    @pytest.mark.it('generates package.json for a project')
    def test_package_json(self):
        parsed = json.loads(pnex_flow.storage_default_file('package.json', 'A TEST NAME', 'A TEST SUMMARY',
                                                           'MY FLOW FILE', 'MY CREDENTIALS FILE'))
        assert parsed['name'] == 'A TEST NAME'
        assert parsed['description'] == 'A TEST SUMMARY'
        assert parsed['node-red']['settings']['flowFile'] == 'MY FLOW FILE'
        assert parsed['node-red']['settings']['credentialsFile'] == 'MY CREDENTIALS FILE'

    @pytest.mark.it('generates README.md for a project')
    def test_readme(self):
        generated = pnex_flow.storage_default_file('README.md', 'A TEST NAME', 'A TEST SUMMARY')
        assert re.search('A TEST NAME', generated)
        assert re.search('A TEST SUMMARY', generated)

    @pytest.mark.it('generates .gitignore for a project')
    def test_gitignore(self):
        assert len(pnex_flow.storage_default_file('.gitignore', 'A TEST NAME', 'A TEST SUMMARY')) > 0
