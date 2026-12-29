//! Host tests for the zero-dependency JavaScript runtime.

use super::*;
use crate::web::dom::{parse_html, DomStore};
use crate::web::layout::PaintKind;
use alloc::string::ToString;

fn runtime(html: &str) -> (JsRuntime, crate::web::dom::DomHandle) {
    let handle = DomStore::new(parse_html(html));
    (JsRuntime::new(handle.clone(), "http://example.com/demo.html"), handle)
}

fn run_str(rt: &mut JsRuntime, src: &str) -> String {
    match rt.run_source(src) {
        Ok(_) => {}
        Err(e) => panic!("script failed: {} in {}", e.message, src),
    }
    match rt.lookup_var("__r") {
        Some(v) => v.to_string_val(),
        None => "<missing>".to_string(),
    }
}

fn eval(rt: &mut JsRuntime, expr: &str) -> String {
    run_str(rt, &alloc::format!("var __r; __r = ({});", expr))
}

fn eval_num(rt: &mut JsRuntime, expr: &str) -> f64 {
    match rt.run_source(&alloc::format!("var __n; __n = ({});", expr)) {
        Ok(_) => match rt.lookup_var("__n") {
            Some(Value::Number(n)) => n,
            other => panic!("expected number for {}: {:?}", expr, other.map(|v| v.to_string_val())),
        },
        Err(e) => panic!("script failed: {} in {}", e.message, expr),
    }
}

fn layout_text(rt: &JsRuntime, w: i32, h: i32) -> String {
    let dom = rt.dom_handle();
    let layout = crate::web::render_dom(&dom.borrow(), w, h);
    let mut out = String::new();
    for b in &layout.boxes {
        if let PaintKind::Text { text, .. } = &b.kind {
            out.push_str(text);
            out.push(' ');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Core language
// ---------------------------------------------------------------------------

#[test]
fn arithmetic_strings_and_operators() {
    let (mut rt, _) = runtime("<html><body></body></html>");
    assert_eq!(eval_num(&mut rt, "1 + 2 * 3"), 7.0);
    assert_eq!(eval_num(&mut rt, "(1 + 2) * 3"), 9.0);
    assert_eq!(eval_num(&mut rt, "10 / 4"), 2.5);
    assert_eq!(eval_num(&mut rt, "10 % 3"), 1.0);
    assert_eq!(eval_num(&mut rt, "2 ** 10"), 1024.0);
    assert_eq!(eval_num(&mut rt, "-3 + 1"), -2.0);
    assert_eq!(eval_num(&mut rt, "~0"), -1.0);
    assert_eq!(eval_num(&mut rt, "5 & 3"), 1.0);
    assert_eq!(eval_num(&mut rt, "5 | 2"), 7.0);
    assert_eq!(eval_num(&mut rt, "5 ^ 1"), 4.0);
    assert_eq!(eval_num(&mut rt, "1 << 4"), 16.0);
    assert_eq!(eval_num(&mut rt, "0xff"), 255.0);
    assert_eq!(eval_num(&mut rt, "0b101"), 5.0);
    assert_eq!(eval_num(&mut rt, "0o17"), 15.0);
    assert_eq!(eval_num(&mut rt, "1_000 + 1"), 1001.0);
    assert_eq!(eval(&mut rt, "\"a\" + 1 + true"), "a1true");
    assert_eq!(eval(&mut rt, "typeof \"x\""), "string");
    assert_eq!(eval(&mut rt, "typeof missingVar"), "undefined");
    assert_eq!(eval(&mut rt, "true && \"yes\" || \"no\""), "yes");
    assert_eq!(eval(&mut rt, "false ? 1 : 2"), "2");
    assert_eq!(eval(&mut rt, "null ?? \"fallback\""), "fallback");
    assert_eq!(eval(&mut rt, "\"abc\".length"), "3");
    // Template literals are supported as plain strings (no interpolation).
    assert_eq!(eval(&mut rt, "`hi ${1 + 2}`"), "hi ${1 + 2}");
    assert_eq!(eval(&mut rt, "1 == \"1\""), "true");
    assert_eq!(eval(&mut rt, "1 === \"1\""), "false");
    assert_eq!(eval(&mut rt, "1 !== 2"), "true");
    assert_eq!(eval(&mut rt, "\"b\" > \"a\""), "true");
    assert_eq!(eval(&mut rt, "2 in {a: 1, 2: 3}"), "true");
    assert_eq!(eval(&mut rt, "delete ({a: 1}).a"), "true");
    run_str(&mut rt, "var obj = {a: 1}; var del = delete obj.a; var __r = obj.a;");
    assert_eq!(rt.lookup_var("__r").unwrap().is_undefined(), true);
    assert_eq!(rt.lookup_var("del").unwrap().to_string_val(), "true");
}

#[test]
fn variables_control_flow_and_functions() {
    let (mut rt, _) = runtime("<html><body></body></html>");
    let src = r#"
        let total = 0;
        for (let i = 0; i < 10; i++) { total += i; }
        let j = 0;
        while (j < 5) { j++; }
        do { j--; } while (j > 3);
        let evens = 0;
        for (let k = 0; k < 10; k++) {
            if (k % 2 !== 0) continue;
            if (k > 6) break;
            evens++;
        }
        function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
        const add = (a, b) => a + b;
        var __r = [total, j, evens, fib(10), add(2, 3)].join(",");
    "#;
    assert_eq!(run_str(&mut rt, src), "45,3,4,55,5");
}

#[test]
fn closures_and_objects() {
    let (mut rt, _) = runtime("<html><body></body></html>");
    let src = r#"
        function makeCounter(start) {
            var n = start;
            return function(step) { n += (step || 1); return n; };
        }
        var c = makeCounter(10);
        c(); c(5);
        var obj = { x: 1, y: 2, sum() { return this.x + this.y; } };
        var proto = Object.keys(obj).join("|");
        var __r = [c(), obj.sum(), proto, obj["y"]].join(",");
    "#;
    assert_eq!(run_str(&mut rt, src), "17,3,x|y|sum,2");
}

#[test]
fn arrays_and_strings() {
    let (mut rt, _) = runtime("<html><body></body></html>");
    let src = r#"
        var a = [5, 1, 4, 2, 3];
        a.push(6);
        a.pop();
        a.unshift(0);
        var b = a.slice(1, 4);
        var sorted = a.slice().sort((x, y) => x - y).join("-");
        var mapped = [1, 2, 3].map(x => x * 2).filter(x => x > 2).reduce((s, x) => s + x, 0);
        var found = [1, 2, 3].findIndex(x => x === 2);
        var has = [1, NaN].includes(NaN);
        var sp = [1, 2, 3, 4];
        var rem = sp.splice(1, 2, 9, 8);
        var __r = [
            a.join(","), b.join(","), sorted, mapped, found, has, rem.join(","), sp.join(","),
            "  Hello  ".trim().toLowerCase(), "abc".slice(-2), "a,b,c".split(",").length,
            "abc".replace("b", "X"), "x".repeat(3), "5".padStart(3, "0"),
        ].join("|");
    "#;
    assert_eq!(
        run_str(&mut rt, src),
        "0,5,1,4,2,3|5,1,4|0-1-2-3-4-5|10|1|true|2,3|1,9,8,4|hello|bc|3|aXc|xxx|005"
    );
    assert_eq!(eval(&mut rt, "[3, 1, 2].sort().join(\",\")"), "1,2,3");
    assert_eq!(eval(&mut rt, "[1, 2, 3].includes(2)"), "true");
    assert_eq!(eval(&mut rt, "[1, 2, 3].at(-1)"), "3");
    assert_eq!(eval(&mut rt, "String.fromCharCode"), "undefined");
    assert_eq!(eval(&mut rt, "\"abc\".charCodeAt(1)"), "98");
    assert_eq!(eval(&mut rt, "\"abc\".includes(\"b\")"), "true");
    assert_eq!(eval(&mut rt, "parseInt(\"42px\", 10)"), "42");
    assert_eq!(eval(&mut rt, "parseFloat(\"3.5rem\")"), "3.5");
    assert_eq!(eval(&mut rt, "(255).toString(16)"), "ff");
    assert_eq!(eval(&mut rt, "(1.234).toFixed(2)"), "1.23");
}

#[test]
fn try_catch_finally_and_fatal_limits() {
    let (mut rt, _) = runtime("<html><body></body></html>");
    let src = r#"
        var log = [];
        try {
            throw new Error("boom");
        } catch (e) {
            log.push("caught:" + e.message);
        } finally {
            log.push("finally");
        }
        function risky() { throw "plain"; }
        try { risky(); } catch (e) { log.push("plain:" + e); }
        var __r = log.join(",");
    "#;
    assert_eq!(run_str(&mut rt, src), "caught:boom,finally,plain:plain");
    // Runtime errors are also catchable.
    run_str(
        &mut rt,
        "var caught = false; try { null.foo; } catch (e) { caught = true; } var __r = String(caught);",
    );
    assert_eq!(rt.lookup_var("__r").unwrap().to_string_val(), "true");
    // Infinite loops are stopped by the step budget and are NOT catchable.
    let err = rt
        .run_source("try { while (true) { } } catch (e) { var swallowed = true; }")
        .err()
        .expect("runaway loop must fail");
    assert!(err.fatal);
    assert!(err.message.contains("execution limit"));
    // Deep recursion is bounded too.
    let err = rt
        .run_source("function f(n) { return f(n + 1); } f(0);")
        .err()
        .expect("unbounded recursion must fail");
    assert!(err.fatal);
}

// ---------------------------------------------------------------------------
// Math / JSON
// ---------------------------------------------------------------------------

#[test]
fn math_and_json() {
    let (mut rt, _) = runtime("<html><body></body></html>");
    assert_eq!(eval_num(&mut rt, "Math.floor(2.9)"), 2.0);
    assert_eq!(eval_num(&mut rt, "Math.ceil(-2.1)"), -2.0);
    assert_eq!(eval_num(&mut rt, "Math.round(2.5)"), 3.0);
    assert_eq!(eval_num(&mut rt, "Math.abs(-4)"), 4.0);
    assert_eq!(eval_num(&mut rt, "Math.trunc(-4.9)"), -4.0);
    assert_eq!(eval_num(&mut rt, "Math.sign(-3)"), -1.0);
    assert_eq!(eval_num(&mut rt, "Math.sqrt(81)"), 9.0);
    assert_eq!(eval_num(&mut rt, "Math.pow(2, 10)"), 1024.0);
    assert_eq!(eval_num(&mut rt, "Math.min(3, 1, 2)"), 1.0);
    assert_eq!(eval_num(&mut rt, "Math.max(3, 1, 2)"), 3.0);
    assert_eq!(eval_num(&mut rt, "Math.imul(2, 3)"), 6.0);
    assert_eq!(eval_num(&mut rt, "Math.clz32(1)"), 31.0);
    let r = eval_num(&mut rt, "Math.random()");
    assert!((0.0..1.0).contains(&r));
    assert_eq!(
        eval(
            &mut rt,
            "JSON.stringify({a: 1, b: [true, null, \"x\\n\"], c: undefined, d: () => 1})"
        ),
        "{\"a\":1,\"b\":[true,null,\"x\\n\"]}"
    );
    assert_eq!(
        eval(&mut rt, "JSON.stringify([undefined, function () {}, NaN, Infinity])"),
        "[null,null,null,null]"
    );
    assert_eq!(
        eval(
            &mut rt,
            "(function(){ var o = JSON.parse('{\"x\":[1,2,{\"y\":\"ok\"}],\"u\":\"\\u00e9\"}'); return o.x[2].y + o.u; })()"
        ),
        "oké"
    );
    // Circular structures fail cleanly (catchable).
    let err = rt
        .run_source("var a = {}; a.self = a; JSON.stringify(a);")
        .err()
        .expect("circular JSON must fail");
    assert!(err.message.contains("circular"));
    // Required fixture without the undefined-key filter check.
}

// ---------------------------------------------------------------------------
// DOM, styles, events
// ---------------------------------------------------------------------------

#[test]
fn dom_queries_mutation_style_and_classes() {
    let html = r#"<html><head><style>.hot{color:#c00}</style><title>Old</title></head>
        <body><div id="app" class="box"><p class="lead">Hello</p><a href="/next">Next</a></div>
        <ul id="list"></ul></body></html>"#;
    let (mut rt, handle) = runtime(html);
    let src = r##"
        var app = document.getElementById("app");
        var lead = document.querySelector(".lead");
        document.title = "New Title";
        lead.textContent = "Changed " + document.title;
        var a = document.querySelector("a");
        a.setAttribute("data-state", "on");
        var seen = a.getAttribute("data-state");
        a.classList.add("hot");
        a.classList.toggle("active");
        a.style.backgroundColor = "#00ff00";
        app.style.setProperty("padding", "8px");
        var list = document.getElementById("list");
        for (var i = 0; i < 3; i++) {
            var li = document.createElement("li");
            li.textContent = "Item " + i;
            if (i === 1) li.classList.add("hot");
            list.appendChild(li);
        }
        var removed = list.removeChild(list.firstChild);
        var count = document.querySelectorAll("#list li").length;
        var __r = [seen, document.title, count, removed.textContent, a.getAttribute("style"),
            a.className, document.body.contains(lead)].join("|");
    "##;
    assert_eq!(
        run_str(&mut rt, src),
        "on|New Title|2|Item 0|background-color: #00ff00|hot active|true"
    );
    let rev = handle.revision();
    assert!(rev > 0);
    let text = layout_text(&rt, 640, 480);
    assert!(text.contains("Changed New Title"), "text was: {}", text);
    assert!(text.contains("Item 1"));
    assert!(!text.contains("Item 0"));
    assert!(text.contains("Next"));

    // innerHTML round trip and serialization.
    let src = r#"
        var d = document.createElement("div");
        d.innerHTML = "<b>bold</b> <span class='x'>two</span>";
        var __r = d.querySelector("b").textContent + "|" + d.querySelector(".x").textContent
            + "|" + d.children.length + "|" + d.childNodes.length;
    "#;
    assert_eq!(run_str(&mut rt, src), "bold|two|2|3");
    run_str(
        &mut rt,
        "var box = document.getElementById('app'); box.innerHTML = '<em id=\"ins\">Inserted</em>'; var __r = document.getElementById('ins').textContent;",
    );
    assert_eq!(rt.lookup_var("__r").unwrap().to_string_val(), "Inserted");
    let text = layout_text(&rt, 640, 480);
    assert!(text.contains("Inserted"));
    assert!(!text.contains("Changed New Title"));
}

#[test]
fn live_style_and_attr_mutation_rerender() {
    let html = r#"<html><head><style>#msg{color:#111} #plain{color:#111}</style></head>
        <body><div id="msg">Status</div><div id="plain">Plain</div><button id="go" onclick="go()">Go</button></body></html>"#;
    let (mut rt, handle) = runtime(html);
    let src = r##"
        var clicks = 0;
        function go() {
            clicks++;
            var m = document.getElementById("msg");
            m.textContent = "Clicks: " + clicks;
            m.style.color = "#ff0000";
            m.classList.add("hot");
        }
        var __r = "ok";
    "##;
    assert_eq!(run_str(&mut rt, src), "ok");
    let before = layout_text(&rt, 640, 480);
    assert!(before.contains("Status"));
    let button = {
        let d = handle.borrow();
        d.find_first("button").unwrap()
    };
    let res = rt.dispatch_event(button, "click", 10, 20);
    assert_eq!(res.invoked, 1);
    assert_eq!(res.errors, 0);
    let after = layout_text(&rt, 640, 480);
    assert!(after.contains("Clicks: 1"), "after: {}", after);
    let layout = crate::web::render_dom(&handle.borrow(), 640, 480);
    let inline_color = layout
        .boxes
        .iter()
        .find_map(|b| match &b.kind {
            PaintKind::Text { text, color, .. } if text.contains("Clicks") => Some(*color),
            _ => None,
        })
        .expect("message painted");
    assert_eq!((inline_color.r, inline_color.g, inline_color.b), (255, 0, 0));

    // Editing a <style> element's textContent must affect the next layout.
    run_str(
        &mut rt,
        "document.querySelector('style').textContent = '#msg{color:#111} #plain{color:#0000ff}'; var __r = 'ok';",
    );
    let layout = crate::web::render_dom(&handle.borrow(), 640, 480);
    let mut plain_color = None;
    for b in &layout.boxes {
        if let PaintKind::Text { text, color, .. } = &b.kind {
            if text.contains("Plain") {
                plain_color = Some(*color);
            }
        }
    }
    let c = plain_color.expect("plain text painted");
    assert_eq!((c.r, c.g, c.b), (0, 0, 255));
}

#[test]
fn inline_and_listener_events_bubble_and_cancel() {
    let html = r#"<html><body>
        <div id="outer" onclick="this.setAttribute('data-clicked','1')">
          <button id="inner" onclick="return false;">Run</button>
          <a id="link" href="/next">Next</a>
        </div></body></html>"#;
    let (mut rt, handle) = runtime(html);
    run_str(
        &mut rt,
        r#"
        var order = [];
        var outer = document.getElementById("outer");
        var inner = document.getElementById("inner");
        var link = document.getElementById("link");
        outer.addEventListener("click", function(e) {
            order.push("outer:" + (e.target === inner ? "inner" : "other") + ":" + (e.currentTarget === outer ? "cur" : "bad"));
        });
        inner.addEventListener("click", function(e) {
            order.push("inner");
        });
        link.addEventListener("click", function(e) {
            order.push("link");
            e.preventDefault();
        });
        var __r = "ok";
    "#,
    );
    let inner = handle.borrow().get_element_by_id("inner").unwrap();
    let res = rt.dispatch_event(inner, "click", 5, 6);
    assert_eq!(res.invoked, 4);
    assert!(res.default_prevented);
    assert_eq!(
        rt.lookup_var("order").unwrap().to_string_val(),
        "inner,outer:inner:cur"
    );
    // Inline handler returning false also cancels.
    let link = handle.borrow().get_element_by_id("link").unwrap();
    let res = rt.dispatch_event(link, "click", 7, 8);
    assert!(res.default_prevented);
    assert_eq!(
        rt.lookup_var("order").unwrap().to_string_val(),
        "inner,outer:inner:cur,link,outer:other:cur"
    );

    // stopPropagation stops bubbling but not the current target's other listeners.
    run_str(
        &mut rt,
        r#"
        var stopLog = [];
        inner.addEventListener("click", function(e) { stopLog.push("first"); e.stopPropagation(); });
        inner.addEventListener("click", function(e) { stopLog.push("second"); });
        outer.addEventListener("click", function(e) { stopLog.push("outer"); });
        var __r = "ok";
    "#,
    );
    let res = rt.dispatch_event(inner, "click", 0, 0);
    assert!(res.invoked >= 3);
    let log = rt.lookup_var("stopLog").unwrap().to_string_val();
    assert_eq!(log, "first,second");
    let outer = handle.borrow().get_element_by_id("outer").unwrap();
    assert_eq!(handle.borrow().attr(outer, "data-clicked"), Some("1"));
}

#[test]
fn document_events_scripts_and_navigation() {
    let html = r#"<html><body>
        <div id="out"></div>
        <script>var started = "yes"; document.getElementById("out").textContent = "boot";</script>
        <script type="text/template">var ignored = true;</script>
        <script src="external.js">var skipped = true;</script>
        <script>
            document.addEventListener("DOMContentLoaded", function() {
                document.getElementById("out").textContent += "|dcl";
            });
            window.addEventListener("load", function() { window.loaded = 1; });
            location.href = "page2.html";
        </script>
    </body></html>"#;
    let (mut rt, handle) = runtime(html);
    let report = rt.run_document_scripts();
    assert_eq!(report.scripts, 2);
    assert_eq!(report.skipped, 2);
    assert_eq!(report.errors, 0);
    assert_eq!(
        handle.borrow().get_element_by_id("out").map(|id| handle.borrow().text_content(id)),
        Some("boot|dcl".to_string())
    );
    assert_eq!(rt.lookup_var("loaded").unwrap().to_string_val(), "1");
    assert!(rt.lookup_var("ignored").is_none());
    assert!(rt.lookup_var("skipped").is_none());
    assert_eq!(rt.take_pending_navigation().as_deref(), Some("page2.html"));
    assert!(!rt.has_pending_navigation());
}

#[test]
fn element_at_and_click_targets() {
    let html = r#"<html><body style="margin:0">
        <div id="a" style="width:200px;height:60px;background:#eee">Area A</div>
        <div id="b" style="width:200px;height:60px;background:#ddd"><a href="/go">Go</a></div>
    </body></html>"#;
    let (mut rt, handle) = runtime(html);
    let layout = crate::web::render_dom(&handle.borrow(), 400, 300);
    let a = handle.borrow().get_element_by_id("a").unwrap();
    let hit = crate::web::element_at(&layout, 20, 20);
    assert_eq!(hit, Some(a));
    let hit_b = crate::web::element_at(&layout, 20, 90);
    let b = handle.borrow().get_element_by_id("b").unwrap();
    assert_eq!(hit_b, Some(b));
    // Links pad the hit target to their enclosing region.
    assert!(!layout.links.is_empty());
    let link = &layout.links[0];
    assert_eq!(crate::web::link_node_at(&layout, link.rect.x + 2, link.rect.y + 2), Some(link.node));
    let _ = &mut rt;
}
