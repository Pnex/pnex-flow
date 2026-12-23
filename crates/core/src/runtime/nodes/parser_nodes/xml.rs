use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::attributes::AttrError;
use quick_xml::events::{BytesStart, Event};
use serde::Deserialize;

use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

/// The options of the xml2js parser that PNeX Flow has (xml2js 0.6 `defaults["0.2"]`).
#[derive(Debug, Clone)]
pub struct Xml2jsOptions {
    pub explicit_array: bool,
    pub explicit_root: bool,
    pub merge_attrs: bool,
    pub explicit_charkey: bool,
    pub ignore_attrs: bool,
    pub trim: bool,
    pub normalize: bool,
    pub normalize_tags: bool,
    pub empty_tag: Variant,
    pub charkey: String,
    pub attrkey: String,
}

impl Default for Xml2jsOptions {
    fn default() -> Self {
        Xml2jsOptions {
            explicit_array: true,
            explicit_root: true,
            merge_attrs: false,
            explicit_charkey: false,
            ignore_attrs: false,
            trim: false,
            normalize: false,
            normalize_tags: false,
            empty_tag: Variant::String(String::new()),
            charkey: "_".to_string(),
            attrkey: "$".to_string(),
        }
    }
}

/// The options of xml2js that need a feature PNeX Flow does not have: a node error, never an
/// option that is accepted and then ignored (D8).
const UNSUPPORTED_PARSE_OPTIONS: [&str; 11] = [
    "xmlns",
    "explicitChildren",
    "preserveChildrenOrder",
    "charsAsChildren",
    "includeWhiteChars",
    "validator",
    "tagNameProcessors",
    "attrNameProcessors",
    "attrValueProcessors",
    "valueProcessors",
    "chunkSize",
];

fn truthy(value: &Variant) -> bool {
    !matches!(value, Variant::Null | Variant::Bool(false))
        && value.as_str() != Some("")
        && value.as_number().and_then(|n| n.as_f64()) != Some(0.0)
}

impl Xml2jsOptions {
    /// The xml2js options of `msg.options`, over the defaults.
    fn from_msg(options: Option<&Variant>) -> crate::Result<Self> {
        let mut opts = Xml2jsOptions::default();
        let Some(map) = options.and_then(Variant::as_object) else {
            return Ok(opts);
        };
        for key in UNSUPPORTED_PARSE_OPTIONS {
            if map.get(key).is_some_and(truthy) {
                return Err(PnexFlowError::NotSupported(format!("the xml2js option `{key}` of the XML node")).into());
            }
        }
        if map.get("strict").is_some_and(|v| !truthy(v)) {
            return Err(PnexFlowError::NotSupported("the xml2js option `strict: false` of the XML node".into()).into());
        }
        let flag = |key: &str, default: bool| map.get(key).map(truthy).unwrap_or(default);
        opts.explicit_array = flag("explicitArray", opts.explicit_array);
        opts.explicit_root = flag("explicitRoot", opts.explicit_root);
        opts.merge_attrs = flag("mergeAttrs", opts.merge_attrs);
        opts.explicit_charkey = flag("explicitCharkey", opts.explicit_charkey);
        opts.ignore_attrs = flag("ignoreAttrs", opts.ignore_attrs);
        opts.trim = flag("trim", opts.trim);
        opts.normalize = flag("normalize", opts.normalize);
        opts.normalize_tags = flag("normalizeTags", opts.normalize_tags);
        if let Some(tag) = map.get("emptyTag") {
            opts.empty_tag = tag.clone();
        }
        if let Some(Variant::String(key)) = map.get("attrkey").filter(|v| truthy(v)) {
            opts.attrkey = key.clone();
        }
        if let Some(Variant::String(key)) = map.get("charkey").filter(|v| truthy(v)) {
            opts.charkey = key.clone();
        }
        Ok(opts)
    }
}

#[derive(Debug)]
#[flow_node("xml", red_name = "XML")]
struct XmlNode {
    base: BaseFlowNodeState,
    config: XmlNodeConfig,
}

impl XmlNode {
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let xml_config = XmlNodeConfig::deserialize(&config.rest)?;
        Ok(Box::new(XmlNode { base: state, config: xml_config }))
    }
}

#[derive(Deserialize, Debug)]
struct XmlNodeConfig {
    /// Property name to operate on (default: "payload")
    #[serde(default = "default_property")]
    property: String,

    /// Attribute key name
    #[serde(default)]
    attr: Option<String>,

    /// Character key name
    #[serde(default)]
    chr: Option<String>,
}

fn default_property() -> String {
    "payload".to_string()
}

#[cfg(feature = "nodes_xml")]
impl XmlNode {
    async fn process_xml(&self, msg: MsgHandle) -> crate::Result<()> {
        let mut msg_guard = msg.write().await;
        let Some(value) = msg_guard.get_nav(&self.config.property) else {
            // No property: pass the message on.
            drop(msg_guard);
            return self.fan_out_one(Envelope { port: 0, msg }, CancellationToken::new()).await;
        };
        let result = match value {
            Variant::String(xml_string) => {
                let mut options = Xml2jsOptions::from_msg(msg_guard.get("options"))?;
                // `node.attrkey || options.attrkey || '$'`: the node settings win, for the parser only.
                if let Some(attr) = self.config.attr.as_ref().filter(|a| !a.is_empty()) {
                    options.attrkey = attr.clone();
                }
                if let Some(chr) = self.config.chr.as_ref().filter(|c| !c.is_empty()) {
                    options.charkey = chr.clone();
                }
                xml_to_variant(xml_string, &options)?
            }
            Variant::Object(_) | Variant::Array(_) => {
                let options = BuilderOptions::from_msg(msg_guard.get("options"))?;
                Variant::String(build_xml(value, &options)?)
            }
            _ => {
                // Upstream warns and drops the message.
                drop(msg_guard);
                self.publish_node_log("WARN", "xml.errors.xml_js".to_owned());
                return Ok(());
            }
        };
        msg_guard.set_nav(&self.config.property, result, true)?;
        drop(msg_guard);
        self.fan_out_one(Envelope { port: 0, msg }, CancellationToken::new()).await
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for XmlNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let node = self.clone();

            with_uow(node.as_ref(), stop_token.clone(), |node, msg| async move { node.process_xml(msg).await }).await;
        }
    }
}

/// An element that the parser has open: upstream `onopentag` pushes `obj` with `#name`.
struct OpenElement {
    name: String,
    obj: VariantObjectMap,
    cdata: bool,
}

/// shortcut: the readers of a `Variant` (drop, serialization, the function nodes) recurse on it, so a deep
/// document would overflow their stack. Upstream has no limit: raise it if a real document needs more.
const MAX_DEPTH: usize = 256;

fn sax_error(message: &str) -> anyhow::Error {
    PnexFlowError::InvalidOperation(format!("Error: {message}")).into()
}

/// The `parseString` of xml2js 0.6: `onopentag`, `ontext`, `oncdata` and `onclosetag` of its parser.
pub(crate) fn xml_to_variant(xml_string: &str, options: &Xml2jsOptions) -> crate::Result<Variant> {
    let mut reader = Reader::from_reader(xml_string.as_bytes());
    let mut stack: Vec<OpenElement> = Vec::new();

    let assign_or_push = |obj: &mut VariantObjectMap, key: &str, value: Variant| match obj.get_mut(key) {
        None if options.explicit_array => {
            obj.insert(key.to_owned(), Variant::Array(vec![value]));
        }
        None => {
            obj.insert(key.to_owned(), value);
        }
        Some(Variant::Array(items)) => items.push(value),
        Some(existing) => {
            let first = std::mem::replace(existing, Variant::Null);
            *existing = Variant::Array(vec![first, value]);
        }
    };
    let open = |e: &BytesStart, depth: usize| -> crate::Result<OpenElement> {
        if depth >= MAX_DEPTH {
            return Err(sax_error(&format!("The document has more than {MAX_DEPTH} nested elements")));
        }
        let mut obj = VariantObjectMap::new();
        obj.insert(options.charkey.clone(), Variant::String(String::new()));
        if !options.ignore_attrs {
            for (key, value) in attributes_to_map(e)? {
                if options.merge_attrs {
                    assign_or_push(&mut obj, &key, value);
                } else {
                    let attrs =
                        obj.entry(options.attrkey.clone()).or_insert_with(|| Variant::Object(VariantObjectMap::new()));
                    if let Variant::Object(attrs) = attrs {
                        attrs.insert(key, value);
                    }
                }
            }
        }
        let name = e.name().as_ref().to_string();
        let name = if options.normalize_tags { name.to_lowercase() } else { name };
        Ok(OpenElement { name, obj, cdata: false })
    };
    let append_text = |stack: &mut Vec<OpenElement>, text: &str, cdata: bool| -> crate::Result<()> {
        match stack.last_mut() {
            Some(top) => {
                if let Some(Variant::String(chars)) = top.obj.get_mut(&options.charkey) {
                    chars.push_str(text);
                }
                top.cdata |= cdata;
                Ok(())
            }
            None if text.trim().is_empty() => Ok(()),
            None => Err(sax_error("Non-whitespace before first tag.")),
        }
    };
    // Upstream `onclosetag`: the value of the element, or the result at the root.
    let close = |stack: &mut Vec<OpenElement>| -> Option<Variant> {
        let OpenElement { name, mut obj, cdata } = stack.pop()?;
        let chars = match obj.get(&options.charkey) {
            Some(Variant::String(chars)) => chars.clone(),
            _ => String::new(),
        };
        let mut value;
        let mut empty_str = String::new();
        if chars.trim().is_empty() && !cdata {
            empty_str = chars;
            obj.shift_remove(&options.charkey);
            value = Variant::Object(obj);
        } else {
            let mut chars = if options.trim { chars.trim().to_owned() } else { chars };
            if options.normalize {
                static SPACES: std::sync::LazyLock<regex::Regex> =
                    std::sync::LazyLock::new(|| regex::Regex::new(r"\s{2,}").expect("regex"));
                chars = SPACES.replace_all(&chars, " ").trim().to_owned();
            }
            obj.insert(options.charkey.clone(), Variant::String(chars.clone()));
            value =
                if obj.len() == 1 && !options.explicit_charkey { Variant::String(chars) } else { Variant::Object(obj) };
        }
        if matches!(&value, Variant::Object(o) if o.is_empty()) {
            value = match &options.empty_tag {
                Variant::String(tag) if tag.is_empty() => Variant::String(empty_str),
                tag => tag.clone(),
            };
        }
        match stack.last_mut() {
            Some(parent) => {
                assign_or_push(&mut parent.obj, &name, value);
                None
            }
            None if options.explicit_root => {
                let mut root = VariantObjectMap::new();
                root.insert(name, value);
                Some(Variant::Object(root))
            }
            None => Some(value),
        }
    };

    loop {
        let event = reader.read_event().map_err(|e| match e {
            quick_xml::Error::IllFormed(quick_xml::errors::IllFormedError::MismatchedEndTag { .. })
            | quick_xml::Error::IllFormed(quick_xml::errors::IllFormedError::UnmatchedEndTag(_)) => {
                sax_error("Unexpected close tag")
            }
            other => PnexFlowError::InvalidOperation(format!("Error: {other}")).into(),
        })?;
        match event {
            Event::Start(ref e) => {
                let element = open(e, stack.len())?;
                stack.push(element);
            }
            Event::Empty(ref e) => {
                let element = open(e, stack.len())?;
                stack.push(element);
                if let Some(result) = close(&mut stack) {
                    return Ok(result);
                }
            }
            Event::Text(ref e) => append_text(&mut stack, e, false)?,
            Event::GeneralRef(ref e) => {
                let text = match e.resolve_char_ref() {
                    Ok(Some(ch)) => ch.to_string(),
                    _ => match quick_xml::escape::resolve_predefined_entity(e) {
                        Some(text) => text.to_owned(),
                        None => return Err(sax_error("Invalid character entity")),
                    },
                };
                append_text(&mut stack, &text, false)?;
            }
            Event::CData(ref e) => append_text(&mut stack, e, true)?,
            Event::End(_) => {
                if let Some(result) = close(&mut stack) {
                    return Ok(result);
                }
            }
            Event::Eof if stack.is_empty() => return Ok(Variant::Null),
            Event::Eof => return Err(sax_error("Unclosed root tag")),
            _ => {}
        }
    }
}

fn attributes_to_map(e: &BytesStart) -> crate::Result<VariantObjectMap> {
    let mut attrs = VariantObjectMap::new();
    for attr in e.attributes() {
        // The sax parser of xml2js rejects these: its message is what Node-RED logs.
        let attr = match attr {
            Ok(attr) => attr,
            Err(AttrError::ExpectedEq(_) | AttrError::ExpectedValue(_)) => {
                return Err(sax_error("Attribute without value"));
            }
            Err(AttrError::UnquotedValue(_) | AttrError::ExpectedQuote(..)) => {
                return Err(sax_error("Unquoted attribute value"));
            }
            Err(AttrError::Duplicated(..)) => continue,
        };
        let key = attr.key.as_ref().to_string();
        // Not `normalized_value()`: xml2js keeps attribute whitespace as written.
        #[allow(deprecated)]
        let val = attr.unescape_value().map_err(|_| sax_error("Invalid character entity"))?.to_string();
        attrs.insert(key, Variant::String(val));
    }
    Ok(attrs)
}

/// The options of the xml2js `Builder` that PNeX Flow has.
#[derive(Debug, Clone)]
struct BuilderOptions {
    root_name: String,
    attrkey: String,
    charkey: String,
    cdata: bool,
    headless: bool,
    pretty: bool,
    indent: String,
    newline: String,
    /// `version`, `encoding` and `standalone` of the XML declaration.
    xmldec: Vec<(String, String)>,
}

impl BuilderOptions {
    /// Upstream: `msg.options` replaces `{renderOpts: {pretty: false}}`, then xml2js adds its defaults.
    fn from_msg(options: Option<&Variant>) -> crate::Result<Self> {
        let mut opts = BuilderOptions {
            root_name: "root".to_owned(),
            attrkey: "$".to_owned(),
            charkey: "_".to_owned(),
            cdata: false,
            headless: false,
            pretty: true,
            indent: "  ".to_owned(),
            newline: "\n".to_owned(),
            xmldec: vec![
                ("version".into(), "1.0".into()),
                ("encoding".into(), "UTF-8".into()),
                ("standalone".into(), "yes".into()),
            ],
        };
        let Some(map) = options.and_then(Variant::as_object) else {
            opts.pretty = false;
            return Ok(opts);
        };
        if map.get("doctype").is_some_and(truthy) {
            return Err(PnexFlowError::NotSupported("the xml2js option `doctype` of the XML node".into()).into());
        }
        let text = |key: &str| map.get(key).and_then(Variant::as_str).map(str::to_owned);
        opts.root_name = text("rootName").unwrap_or(opts.root_name);
        opts.attrkey = text("attrkey").unwrap_or(opts.attrkey);
        opts.charkey = text("charkey").unwrap_or(opts.charkey);
        opts.cdata = map.get("cdata").is_some_and(truthy);
        opts.headless = map.get("headless").is_some_and(truthy);
        if let Some(render) = map.get("renderOpts").and_then(Variant::as_object) {
            opts.pretty = render.get("pretty").is_some_and(truthy);
            opts.indent = render.get("indent").and_then(Variant::as_str).unwrap_or("  ").to_owned();
            opts.newline = render.get("newline").and_then(Variant::as_str).unwrap_or("\n").to_owned();
        }
        if let Some(dec) = map.get("xmldec").and_then(Variant::as_object) {
            opts.xmldec.clear();
            for key in ["version", "encoding"] {
                if let Some(value) = dec.get(key).filter(|v| truthy(v)) {
                    opts.xmldec.push((key.to_owned(), value_text(value)));
                }
            }
            if let Some(Variant::Bool(standalone)) = dec.get("standalone") {
                opts.xmldec.push(("standalone".into(), if *standalone { "yes" } else { "no" }.into()));
            }
        }
        Ok(opts)
    }
}

/// A node of the document that the builder makes (xmlbuilder `XMLElement`, `XMLText`, `XMLRaw`).
enum XmlItem {
    Element(XmlElement),
    Text(String),
    Raw(String),
}

struct XmlElement {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlItem>,
}

impl XmlElement {
    fn new(name: &str) -> Self {
        XmlElement { name: name.to_owned(), attrs: Vec::new(), children: Vec::new() }
    }
}

/// `String(value)` of the builder.
fn value_text(value: &Variant) -> String {
    match value {
        Variant::String(s) => s.clone(),
        Variant::Number(n) => crate::text::js::number_string(n),
        Variant::Bool(b) => b.to_string(),
        Variant::Null => String::new(),
        Variant::Object(_) => "[object Object]".to_owned(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn requires_cdata(text: &str) -> bool {
    text.contains(['&', '<', '>'])
}

fn wrap_cdata(text: &str) -> String {
    format!("<![CDATA[{}]]>", text.replacen("]]>", "]]]]><![CDATA[>", 1))
}

/// The `render` function of the xml2js `Builder`.
fn render_into(element: &mut XmlElement, value: &Variant, options: &BuilderOptions) {
    let text_item = |text: String| {
        if options.cdata && requires_cdata(&text) { XmlItem::Raw(wrap_cdata(&text)) } else { XmlItem::Text(text) }
    };
    match value {
        Variant::Null => {}
        Variant::Array(items) => {
            for item in items {
                if let Variant::Object(map) = item {
                    for (key, entry) in map {
                        let mut child = XmlElement::new(key);
                        render_into(&mut child, entry, options);
                        element.children.push(XmlItem::Element(child));
                    }
                }
            }
        }
        Variant::Object(map) => {
            for (key, child) in map {
                if *key == options.attrkey {
                    if let Variant::Object(attrs) = child {
                        for (name, value) in attrs.iter().filter(|(_, v)| !matches!(v, Variant::Null)) {
                            element.attrs.push((name.clone(), value_text(value)));
                        }
                    }
                } else if *key == options.charkey {
                    element.children.push(text_item(value_text(child)));
                } else if let Variant::Array(entries) = child {
                    for entry in entries {
                        let mut el = XmlElement::new(key);
                        match entry {
                            Variant::String(text) => el.children.push(text_item(text.clone())),
                            other => render_into(&mut el, other, options),
                        }
                        element.children.push(XmlItem::Element(el));
                    }
                } else {
                    let mut el = XmlElement::new(key);
                    match child {
                        Variant::Object(_) => render_into(&mut el, child, options),
                        other => el.children.push(text_item(value_text(other))),
                    }
                    element.children.push(XmlItem::Element(el));
                }
            }
        }
        other => element.children.push(text_item(value_text(other))),
    }
}

fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\r', "&#xD;")
}

fn escape_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
        .replace('\t', "&#x9;")
        .replace('\n', "&#xA;")
        .replace('\r', "&#xD;")
}

/// The string writer of xmlbuilder 15 (`XMLWriterBase`), with `allowEmpty: false`.
fn write_element(out: &mut String, element: &XmlElement, level: usize, options: &BuilderOptions) {
    let (indent, newline) =
        if options.pretty { (options.indent.repeat(level), options.newline.as_str()) } else { (String::new(), "") };
    out.push_str(&indent);
    out.push('<');
    out.push_str(&element.name);
    for (name, value) in &element.attrs {
        out.push_str(&format!(" {name}=\"{}\"", escape_attr(value)));
    }
    let empty = element.children.iter().all(|c| matches!(c, XmlItem::Text(t) | XmlItem::Raw(t) if t.is_empty()));
    if empty {
        out.push_str("/>");
    } else if options.pretty
        && element.children.len() == 1
        && matches!(element.children[0], XmlItem::Text(_) | XmlItem::Raw(_))
    {
        out.push('>');
        match &element.children[0] {
            XmlItem::Text(text) => out.push_str(&escape_text(text)),
            XmlItem::Raw(raw) => out.push_str(raw),
            XmlItem::Element(_) => {}
        }
        out.push_str(&format!("</{}>", element.name));
    } else {
        out.push('>');
        out.push_str(newline);
        for child in &element.children {
            match child {
                XmlItem::Element(el) => write_element(out, el, level + 1, options),
                XmlItem::Text(text) | XmlItem::Raw(text) => {
                    if options.pretty {
                        out.push_str(&options.indent.repeat(level + 1));
                    }
                    let is_raw = matches!(child, XmlItem::Raw(_));
                    out.push_str(&if is_raw { text.clone() } else { escape_text(text) });
                    out.push_str(newline);
                }
            }
        }
        out.push_str(&indent);
        out.push_str(&format!("</{}>", element.name));
    }
    out.push_str(newline);
}

/// `new xml2js.Builder(options).buildObject(value)`.
fn build_xml(value: &Variant, options: &BuilderOptions) -> crate::Result<String> {
    // One key and the default root name: that key is the root element.
    let (root_name, root_value) = match value {
        Variant::Object(map) if map.len() == 1 && options.root_name == "root" => {
            let (key, inner) = map.iter().next().expect("one key");
            (key.clone(), inner.clone())
        }
        Variant::Array(items) if items.len() == 1 && options.root_name == "root" => ("0".to_owned(), items[0].clone()),
        other => (options.root_name.clone(), other.clone()),
    };
    let mut root = XmlElement::new(&root_name);
    render_into(&mut root, &root_value, options);
    let mut out = String::new();
    if !options.headless {
        out.push_str("<?xml");
        for (key, value) in &options.xmldec {
            out.push_str(&format!(" {key}=\"{value}\""));
        }
        out.push_str("?>");
        if options.pretty {
            out.push_str(&options.newline);
        }
    }
    write_element(&mut out, &root, 0, options);
    // xmlbuilder ends the document without the last newline.
    if options.pretty && out.ends_with(&options.newline) {
        out.truncate(out.len() - options.newline.len());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Outputs of xml2js 0.6.2 (the version of Node-RED 5.0.10) for the same inputs and options.
    #[test]
    fn parse_and_build_as_xml2js() {
        let reference: serde_json::Value =
            serde_json::from_str(include_str!("xml2js_reference.json")).expect("reference");
        for case in reference["parse"].as_array().unwrap() {
            let options = Xml2jsOptions::from_msg(Some(&Variant::from(case[1].clone()))).unwrap();
            let result = xml_to_variant(case[0].as_str().unwrap(), &options).unwrap();
            assert_eq!(serde_json::to_value(&result).unwrap(), case[2], "{case}");
        }
        for case in reference["build"].as_array().unwrap() {
            let options = if case[1].is_null() { None } else { Some(Variant::from(case[1].clone())) };
            let options = BuilderOptions::from_msg(options.as_ref()).unwrap();
            let xml = build_xml(&Variant::from(case[0].clone()), &options).unwrap();
            assert_eq!(xml, case[2].as_str().unwrap(), "{case}");
        }
    }

    #[test]
    fn a_document_nested_too_deep_is_refused() {
        let nested = |depth: usize| format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
        let options = Xml2jsOptions::default();
        assert!(xml_to_variant(&nested(MAX_DEPTH), &options).is_ok());
        for depth in [MAX_DEPTH + 1, 100_000] {
            let error = xml_to_variant(&nested(depth), &options).unwrap_err();
            assert!(error.to_string().contains("nested elements"), "{error}");
        }
    }

    #[test]
    fn options_without_a_port_are_refused() {
        let options = Variant::from(serde_json::json!({"explicitChildren": true}));
        assert!(Xml2jsOptions::from_msg(Some(&options)).is_err());
    }
}
