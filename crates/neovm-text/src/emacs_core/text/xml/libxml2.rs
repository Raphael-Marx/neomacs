//! `libxml-parse-html-region` through libxml2, as GNU Emacs's `src/xml.c` does.
//!
//! GNU parses HTML with libxml2's `htmlReadMemory` and converts the resulting
//! tree with `make_dom`.  HTML tree construction (implied end tags, unquoted
//! attribute values, misnested markup, character references) is what the
//! Lisp-visible DOM is made of, so the same parser is used here instead of
//! approximating its rules.
//!
//! Only the leading fields of libxml2's public node structs are declared.
//! They are the "common part" that `tree.h` documents as fixed, and they have
//! the same layout in every libxml2 2.x release.

use neovm_value::intern::intern;
use neovm_value::value::Value;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::Once;

/// `xmlElementType` values used by GNU `make_dom` (`tree.h`).
const XML_ELEMENT_NODE: c_int = 1;
const XML_TEXT_NODE: c_int = 3;
const XML_CDATA_SECTION_NODE: c_int = 4;
const XML_COMMENT_NODE: c_int = 8;

/// `htmlParserOption` bits (`HTMLparser.h`).
const HTML_PARSE_RECOVER: c_int = 1 << 0;
const HTML_PARSE_NOERROR: c_int = 1 << 5;
const HTML_PARSE_NOWARNING: c_int = 1 << 6;
const HTML_PARSE_NOBLANKS: c_int = 1 << 8;
const HTML_PARSE_NONET: c_int = 1 << 11;

/// The options GNU `parse_region` passes to `htmlReadMemory`.
const GNU_HTML_PARSE_OPTIONS: c_int = HTML_PARSE_RECOVER
    | HTML_PARSE_NONET
    | HTML_PARSE_NOWARNING
    | HTML_PARSE_NOERROR
    | HTML_PARSE_NOBLANKS;

/// Leading fields of `struct _xmlNode`.
#[repr(C)]
struct XmlNode {
    _private: *mut c_void,
    node_type: c_int,
    name: *const c_char,
    children: *mut XmlNode,
    last: *mut XmlNode,
    parent: *mut XmlNode,
    next: *mut XmlNode,
    prev: *mut XmlNode,
    doc: *mut XmlDoc,
    ns: *mut c_void,
    content: *const c_char,
    properties: *mut XmlAttr,
}

/// Leading fields of `struct _xmlAttr`.
#[repr(C)]
struct XmlAttr {
    _private: *mut c_void,
    node_type: c_int,
    name: *const c_char,
    children: *mut XmlNode,
    last: *mut XmlNode,
    parent: *mut XmlNode,
    next: *mut XmlAttr,
}

/// Leading fields of `struct _xmlDoc`.
#[repr(C)]
struct XmlDoc {
    _private: *mut c_void,
    node_type: c_int,
    name: *mut c_char,
    children: *mut XmlNode,
}

// Linked by build.rs (system libxml2, or `NEOMACS_LIBXML2_DIR`).
unsafe extern "C" {
    fn xmlInitParser();
    fn htmlReadMemory(
        buffer: *const c_char,
        size: c_int,
        url: *const c_char,
        encoding: *const c_char,
        options: c_int,
    ) -> *mut XmlDoc;
    fn xmlDocGetRootElement(doc: *const XmlDoc) -> *mut XmlNode;
    fn xmlFreeDoc(doc: *mut XmlDoc);
}

/// Owns a parsed document and frees it on every exit path.
struct Document(*mut XmlDoc);

impl Drop for Document {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `htmlReadMemory`, is non-null, and is
        // freed exactly once here.
        unsafe { xmlFreeDoc(self.0) }
    }
}

/// Text of a libxml2 string (always UTF-8, NUL-terminated).
///
/// # Safety
/// `text` must be null or point to a NUL-terminated string that outlives the
/// call.
unsafe fn lisp_string(text: *const c_char) -> Value {
    // SAFETY: guaranteed by the caller.
    Value::string(unsafe { CStr::from_ptr(text) }.to_string_lossy().as_ref())
}

/// Intern a libxml2 name.
///
/// # Safety
/// As for [`lisp_string`]; `name` must not be null.
unsafe fn lisp_symbol(name: *const c_char) -> Value {
    // SAFETY: guaranteed by the caller.
    Value::from_sym_id(intern(
        unsafe { CStr::from_ptr(name) }.to_string_lossy().as_ref(),
    ))
}

/// GNU `make_dom`: convert NODE and its subtree.  Node kinds GNU does not
/// convert become nil, and nil children are kept, exactly as GNU keeps them.
///
/// # Safety
/// `node` must point into a live document.
unsafe fn make_dom(node: *const XmlNode) -> Value {
    // SAFETY: `node` points into a live document (caller contract); every
    // pointer followed below is a link libxml2 maintains in that document.
    unsafe {
        let node = &*node;
        match node.node_type {
            XML_ELEMENT_NODE => {
                let mut attributes = Vec::new();
                let mut property = node.properties;
                while let Some(attr) = property.as_ref() {
                    // GNU skips an attribute without a value node.
                    if let Some(value) = attr.children.as_ref()
                        && !value.content.is_null()
                    {
                        attributes.push(Value::cons(
                            lisp_symbol(attr.name),
                            lisp_string(value.content),
                        ));
                    }
                    property = attr.next;
                }
                let mut elements = vec![
                    lisp_symbol(node.name),
                    if attributes.is_empty() {
                        Value::NIL
                    } else {
                        Value::list(attributes)
                    },
                ];
                let mut child = node.children;
                while !child.is_null() {
                    elements.push(make_dom(child));
                    child = (*child).next;
                }
                Value::list(elements)
            }
            XML_TEXT_NODE | XML_CDATA_SECTION_NODE if !node.content.is_null() => {
                lisp_string(node.content)
            }
            XML_COMMENT_NODE if !node.content.is_null() => Value::list(vec![
                Value::symbol("comment"),
                Value::NIL,
                lisp_string(node.content),
            ]),
            _ => Value::NIL,
        }
    }
}

/// GNU `parse_region` for HTML: parse DATA (the region's bytes, read as
/// UTF-8 as GNU requests) and return the DOM, or nil when libxml2 returns no
/// document.  BASE_URL only names the document inside libxml2.
pub(super) fn parse_html_region(data: &[u8], base_url: &CStr, discard_comments: bool) -> Value {
    static INIT: Once = Once::new();
    // SAFETY: libxml2 requires `xmlInitParser` before parsing from several
    // threads; it is idempotent and run once.
    INIT.call_once(|| unsafe { xmlInitParser() });

    let Ok(size) = c_int::try_from(data.len()) else {
        return Value::NIL;
    };
    // SAFETY: `data` is valid for `size` bytes and both strings are
    // NUL-terminated.
    let doc = unsafe {
        htmlReadMemory(
            data.as_ptr().cast(),
            size,
            base_url.as_ptr(),
            c"utf-8".as_ptr(),
            GNU_HTML_PARSE_OPTIONS,
        )
    };
    if doc.is_null() {
        return Value::NIL;
    }
    let doc = Document(doc);

    // SAFETY: `doc` stays alive until the end of this function.
    unsafe {
        // With comments kept, collect every top-level node the way GNU does:
        // all but the last are pushed only when non-nil, the last always is.
        let mut result = Vec::new();
        if !discard_comments {
            let mut previous = Value::NIL;
            let mut node = (*doc.0).children;
            while !node.is_null() {
                if !previous.is_nil() {
                    result.push(previous);
                }
                previous = make_dom(node);
                node = (*node).next;
            }
            if !result.is_empty() {
                result.push(previous);
            }
        }
        if result.is_empty() {
            let root = xmlDocGetRootElement(doc.0);
            if root.is_null() {
                Value::NIL
            } else {
                make_dom(root)
            }
        } else {
            let mut top = vec![Value::symbol("top"), Value::NIL];
            top.extend(result);
            Value::list(top)
        }
    }
}
