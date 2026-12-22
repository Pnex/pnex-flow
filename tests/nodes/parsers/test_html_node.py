import os
import pytest
from tests import *

HTML = '<html><body><h1>This is a test page for node 70-HTML</h1><p>There is nothing to read here.</p><ol><li>Blue</li><li>Red</li></ol><span><img src="foo.png"></span></body></html>'

with open(os.path.join(os.path.dirname(__file__), "../../../3rd-party/node-red/test/resources/70-HTML-test-file.html"), encoding="utf-8") as _f:
    HTML_FILE = _f.read()


def _check_parts(msgs, count):
    """Upstream `check_parts`: one `parts.id` for the whole sequence, `type` string, `ch` empty."""
    assert len(msgs) == count
    for index, msg in enumerate(msgs):
        assert msg["topic"] == "bar"
        assert msg["parts"]["id"] == msgs[0]["parts"]["id"]
        assert msg["parts"]["index"] == index
        assert msg["parts"]["count"] == count
        assert msg["parts"]["type"] == "string"
        assert msg["parts"]["ch"] == ""


@pytest.mark.describe('HTML node')
class TestHtmlNode:
    @pytest.mark.asyncio
    @pytest.mark.it('should be loaded')
    async def test_loaded(self):
        pass

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve header contents if asked to by msg.select')
    async def test_select(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html"}, [{"payload":HTML,"select":"body h1"}], 1)
        assert msgs[0]["payload"] == ["This is a test page for node 70-HTML"]

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve header contents if asked to by msg.select - alternative in property')
    async def test_alt_property(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","property":"foo"}, [{"foo":HTML,"select":"h1"}], 1)
        assert msgs[0]["foo"] == ["This is a test page for node 70-HTML"]

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve header contents if asked to by msg.select - alternative in and out properties')
    async def test_alt_in_out(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","property":"foo","outproperty":"bar","tag":"h1"}, [{"foo":HTML}], 1)
        assert msgs[0]["bar"] == ["This is a test page for node 70-HTML"]

    @pytest.mark.asyncio
    @pytest.mark.it('should emit an empty array if no matching elements')
    async def test_empty(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","tag":"h4"}, [{"payload":HTML}], 1)
        assert msgs[0]["payload"] == []

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve paragraph contents when specified')
    async def test_text(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","ret":"text","tag":"p"}, [{"payload":HTML}], 1)
        assert msgs[0]["payload"] == ["There is nothing to read here."]

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve list contents as an array of html as default')
    async def test_html(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","tag":"ol"}, [{"payload":HTML}], 1)
        assert "<li>Blue</li>" in msgs[0]["payload"][0]

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve list contents as an array of text')
    async def test_list_text(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","tag":"ol","ret":"text"}, [{"payload":HTML}], 1)
        assert "Blue" in msgs[0]["payload"][0]

    @pytest.mark.asyncio
    @pytest.mark.it('should fix up a unclosed tag')
    async def test_unclosed(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","tag":"span"}, [{"payload":HTML}], 1)
        assert '<img src="foo.png"/>' in msgs[0]["payload"][0]

    @pytest.mark.asyncio
    @pytest.mark.it('should retrieve an attribute from a tag')
    async def test_attr(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html","tag":"span img","ret":"attr"}, [{"payload":HTML}], 1)
        assert msgs[0]["payload"][0]["src"] == "foo.png"

    @pytest.mark.asyncio
    @pytest.mark.it('should log on error')
    async def test_error_log(self):
        take_node_logs()
        with pytest.raises(RuntimeError):
            await run_single_node_with_msgs_ntimes({"id":"1","type":"html","tag":"p"}, [{"payload":None,"topic":"bar"}], 1, timeout=0.3)
        events = [e for e in take_node_logs() if e["type"] == "html"]
        assert len(events) == 1
        assert "msg" in events[0]
        assert events[0]["level"] == "ERROR"

    @pytest.mark.asyncio
    @pytest.mark.it('should pass through if payload empty')
    async def test_missing(self):
        msgs = await run_single_node_with_msgs_ntimes({"id":"1","type":"html"}, [{"topic":"bar"}], 1)
        assert msgs[0] == {"topic":"bar"}

    @pytest.mark.asyncio
    @pytest.mark.it('should exclude script, style and comment contents when retrieving text')
    async def test_text_only(self):
        msgs = await run_single_node_with_msgs_ntimes({"type": "html", "tag": "div", "ret": "text"}, [
            {"payload": '<div>hello<script>var x = 1;</script><style>.a{}</style><!-- c --> <span>world</span></div>'}], 1)
        assert msgs[0]["payload"] == ["hello world"]

    @pytest.mark.asyncio
    @pytest.mark.it('should exclude script, style and comment contents when retrieving text as multiple msgs')
    async def test_text_only_multi(self):
        msgs = await run_single_node_with_msgs_ntimes({"type": "html", "tag": "p", "ret": "text", "as": "multi"}, [
            {"payload": '<p>one<script>s()</script></p><p><style>.b{}</style>two</p>'}], 2)
        assert [m["payload"] for m in msgs] == ["one", "two"]

    @pytest.mark.asyncio
    @pytest.mark.it('should not encode non-ASCII characters in returned html')
    async def test_non_ascii(self):
        msgs = await run_single_node_with_msgs_ntimes({"type": "html", "tag": "div"}, [
            {"payload": '<div><p title="crème $5">Caf&eacute; 日本語 😀 $5</p>'
                        '<p>a &amp; b &lt;c&gt; &amp;#xE9;<br></p></div>'}], 1)
        assert msgs[0]["payload"] == [
            '<p title="crème $5">Café 日本語 😀 $5</p><p>a &amp; b &lt;c&gt; &amp;#xE9;<br/></p>']

    @pytest.mark.asyncio
    @pytest.mark.it('should not modify character references in comments in returned html')
    async def test_references_in_comments(self):
        msgs = await run_single_node_with_msgs_ntimes({"type": "html", "tag": "div"}, [
            {"payload": '<div><!-- &#xe9; &#x3E; &#x110000; --><p>é</p></div>'}], 1)
        assert msgs[0]["payload"] == ['<!-- &#xe9; &#x3E; &#x110000; --><p>é</p>']

    @pytest.mark.asyncio
    async def test_template_and_foreign_content(self):
        # Checked against cheerio: the content of a template is kept, the prefix of `xlink:href` is not.
        msgs = await run_single_node_with_msgs_ntimes({"type": "html", "tag": "div"}, [
            {"payload": '<div><template><b>x</b></template><svg xlink:href="#a"><path d="M0"/></svg></div>'}], 1)
        assert msgs[0]["payload"] == ['<template><b>x</b></template><svg href="#a"><path d="M0"/></svg>']

    @pytest.mark.describe('multiple messages')
    class TestMultipleMessages:
        @pytest.mark.asyncio
        @pytest.mark.it('should retrieve list contents as html as default with output as multiple msgs')
        async def test_multi_html(self):
            msgs = await run_single_node_with_msgs_ntimes({"type":"html","tag":"ul","as":"multi"}, [{"payload":HTML_FILE,"topic":"bar"}], 2)
            _check_parts(msgs, 2)
            assert "<li>Apple</li>" in msgs[0]["payload"] and "<li>Pear</li>" in msgs[0]["payload"]
            assert "<li>Potato</li>" in msgs[1]["payload"] and "<li>Parsnip</li>" in msgs[1]["payload"]

        @pytest.mark.asyncio
        @pytest.mark.it('should retrieve list contents as html as default with output as multiple msgs - alternative property')
        async def test_multi_html_alt(self):
            msgs = await run_single_node_with_msgs_ntimes({"type":"html","property":"foo","tag":"ul","as":"multi"}, [{"foo":HTML_FILE,"topic":"bar"}], 2)
            _check_parts(msgs, 2)
            assert "<li>Apple</li>" in msgs[0]["foo"] and "<li>Pear</li>" in msgs[0]["foo"]
            assert "<li>Potato</li>" in msgs[1]["foo"] and "<li>Parsnip</li>" in msgs[1]["foo"]

        @pytest.mark.asyncio
        @pytest.mark.it('should not encode non-ASCII characters in html with output as multiple msgs')
        async def test_multi_non_ascii(self):
            msgs = await run_single_node_with_msgs_ntimes({"type": "html", "tag": "div", "as": "multi"}, [
                {"payload": '<div><p>Café crème</p></div><div><p>日本語 😀</p></div>', "topic": "bar"}], 2)
            _check_parts(msgs, 2)
            assert [m["payload"] for m in msgs] == ['<p>Café crème</p>', '<p>日本語 😀</p>']

        @pytest.mark.asyncio
        @pytest.mark.it('should retrieve list contents as text with output as multiple msgs ')
        async def test_multi_text(self):
            msgs = await run_single_node_with_msgs_ntimes({"type":"html","tag":"ul","ret":"text","as":"multi"}, [{"payload":HTML_FILE,"topic":"bar"}], 2)
            _check_parts(msgs, 2)
            assert "Apple" in msgs[0]["payload"] and "Pear" in msgs[0]["payload"]
            assert "Potato" in msgs[1]["payload"] and "Parsnip" in msgs[1]["payload"]

        @pytest.mark.asyncio
        @pytest.mark.it('should retrieve an attribute from a tag')
        async def test_multi_attr(self):
            msgs = await run_single_node_with_msgs_ntimes({"type":"html","ret":"attr","tag":"span img","as":"multi"}, [{"payload":HTML_FILE,"topic":"bar"}], 1)
            assert msgs[0]["payload"]["src"] == "foo.png"
            _check_parts(msgs, 1)

        @pytest.mark.asyncio
        @pytest.mark.it('should not reuse message')
        async def test_multi_reuse(self):
            msgs = await run_single_node_with_msgs_ntimes({"type":"html","tag":"ul","ret":"text","as":"multi"}, [{"payload":HTML_FILE,"topic":"bar"}], 2)
            assert len(msgs) == 2
            assert msgs[0] != msgs[1]
