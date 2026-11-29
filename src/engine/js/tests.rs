use std::collections::HashMap;

use crate::engine::{ConsoleLevel, DisplayCommand, PageDocument};

#[test]
fn js_language_closures_arrays_json_math_and_step_limit() {
    let html = r#"<html><body><div id="out"></div>
    <script>
        function makeAdder(base) {
            let bonus = 1;
            return (x) => base + x + bonus;
        }
        const add10 = makeAdder(10);
        const nums = [1, 2, 3, 4, 5];
        const transformed = nums
            .filter(n => n % 2 === 1)
            .map(n => add10(n))
            .join("-");
        const obj = JSON.parse('{"name":"Uranium-238","fast":true,"score":99}');
        const summary = `${obj.name}:${transformed}:${Math.max(4, 9)}:${typeof add10}:${null ?? "fallback"}`;
        document.getElementById("out").textContent = summary;
        console.log("computed", summary);
        console.warn("warn-msg");
    </script></body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "Uranium-238:12-14-16:9:function:fallback"
    )));
    assert_eq!(doc.console_logs().len(), 2);
    assert_eq!(doc.console_logs()[0].level, ConsoleLevel::Log);
    assert!(doc.console_logs()[0]
        .message
        .contains("Uranium-238:12-14-16:9:function:fallback"));
    assert_eq!(doc.console_logs()[1].level, ConsoleLevel::Warn);

    // Infinite loop halts safely at MAX_JS_STEPS without hanging
    let err = doc.eval_js("while (true) {}").unwrap_err();
    assert!(err.contains("Maximum JS execution step limit"));
    assert!(doc
        .console_logs()
        .iter()
        .any(|e| e.level == ConsoleLevel::Error && e.message.contains("step limit")));

    // Deep recursion halts safely at MAX_JS_CALL_DEPTH
    let rec_err = doc
        .eval_js("function inf() { return inf(); } inf();")
        .unwrap_err();
    assert!(rec_err.contains("call stack depth"));

    // Cyclic JSON.stringify, cyclic Array to_js_string, and oversized repeat stay safe
    let cyc_err = doc
        .eval_js("const cyc = {}; cyc.self = cyc; JSON.stringify(cyc);")
        .unwrap_err();
    assert!(cyc_err.contains("circular"));
    let cyc_arr = doc
        .eval_js("const ca = [1]; ca.push(ca); String(ca);")
        .unwrap();
    assert_eq!(cyc_arr, "1,");
    let rep_err = doc.eval_js("'abcdefghij'.repeat(200000)").unwrap_err();
    assert!(rep_err.contains("String length exceeds limit"));

    doc.clear_console_logs();
    assert!(doc.console_logs().is_empty());
}

#[test]
fn js_dom_mutation_create_append_inner_html_style_classlist_and_storage() {
    let mut init_local = HashMap::new();
    init_local.insert("saved".into(), "42".into());

    let html = r##"<html><head><style>
        .hidden { display: none; }
        .highlight { color: #10b981; }
    </style></head><body>
        <h1 id="hdr">Old</h1>
        <ul id="list"><li class="item">Seed</li></ul>
        <div id="box" data-mode="init">Box</div>
        <input id="inp" type="text" value="start" />
        <input id="chk" type="checkbox" />
        <script>
            const startVal = localStorage.getItem("saved");
            localStorage.setItem("todos", JSON.stringify(["A", "B"]));
            sessionStorage.setItem("tabKey", "S1");
            document.title = `JS-${startVal}`;

            const ul = document.getElementById("list");
            const li = document.createElement("li");
            li.className = "item dynamic";
            li.appendChild(document.createTextNode("Added-" + startVal));
            ul.appendChild(li);

            const box = document.getElementById("box");
            box.classList.add("highlight");
            box.style.backgroundColor = "#1e293b";
            box.dataset.userId = "u99";

            const inp = document.getElementById("inp");
            inp.value = "updated-input";
            const chk = document.getElementById("chk");
            chk.checked = true;
        </script>
    </body></html>"##;

    let mut doc = PageDocument::render_page_with_storage(
        html,
        "",
        800.0,
        600.0,
        init_local,
        HashMap::new(),
    );

    assert_eq!(doc.title(), "JS-42");
    assert!(doc.take_js_storage_dirty());
    assert!(!doc.take_js_storage_dirty());
    assert_eq!(
        doc.js_local_storage().get("todos").map(String::as_str),
        Some("[\"A\",\"B\"]")
    );
    assert_eq!(
        doc.js_session_storage().get("tabKey").map(String::as_str),
        Some("S1")
    );
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "Added-42"
    )));
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "updated-input"
    )));

    // Verify querySelectorAll, dataset, innerHTML, and ancestor cycle guard via eval_js
    assert_eq!(
        doc.eval_js("document.querySelectorAll('#list .item').length")
            .unwrap(),
        "2"
    );
    assert_eq!(
        doc.eval_js("document.getElementById('box').dataset.userId")
            .unwrap(),
        "u99"
    );
    assert_eq!(
        doc.eval_js("document.getElementById('box').getAttribute('data-user-id')")
            .unwrap(),
        "u99"
    );
    assert!(doc
        .eval_js("const u = document.getElementById('list'); u.firstElementChild.appendChild(u);")
        .is_err());

    doc.eval_js("document.getElementById('hdr').innerHTML = '<span>NewHeader</span>';")
        .unwrap();
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "NewHeader"
    )));
}

#[test]
fn js_event_dispatch_bubbling_prevent_default_and_download_attr() {
    let html = r#"<html><body>
        <div id="wrap">
            <button id="btn">ClickMe</button>
            <a id="dl" href="https://example.com/archive.zip" download="pkg.zip"><span id="dl-span">Download</span></a>
        </div>
        <form id="frm" action="uranium://search">
            <input id="q" name="q" value="rust" />
            <button id="sub" type="submit">Go</button>
        </form>
        <div id="inline-btn" onclick="this.textContent = 'InlineClicked';">Tap</div>
        <script>
            let count = 0;
            const btn = document.getElementById("btn");
            const wrap = document.getElementById("wrap");
            btn.addEventListener("click", (e) => {
                count += 1;
                btn.textContent = `Clicked:${count}:${e.type}`;
            });
            wrap.addEventListener("click", () => {
                count += 10;
            });
            document.getElementById("frm").addEventListener("submit", (e) => {
                e.preventDefault();
                document.getElementById("btn").textContent = "SubmitIntercepted";
            });
        </script>
    </body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);

    let btn_id = doc.dom.find_by_id("btn").unwrap().0;
    let res = doc.dispatch_js_event(btn_id, "click");
    assert!(res.handled);
    assert!(!res.prevent_default);
    assert!(res.mutated);
    assert_eq!(doc.eval_js("count").unwrap(), "11");
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "Clicked:1:click"
    )));

    // Submit event dispatched on submit button bubbles to enclosing <form> and sets prevent_default
    let sub_id = doc.dom.find_by_id("sub").unwrap().0;
    let sub_res = doc.dispatch_js_event(sub_id, "submit");
    assert!(sub_res.handled);
    assert!(sub_res.prevent_default);
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "SubmitIntercepted"
    )));

    // Inline onclick="..." attribute executes with `this` bound to element
    let inl_id = doc.dom.find_by_id("inline-btn").unwrap().0;
    let inl_res = doc.dispatch_js_event(inl_id, "click");
    assert!(inl_res.handled);
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "InlineClicked"
    )));

    // O(1) node_download_attr lookup on <a> and nested child <span>
    let dl_span = doc.dom.find_by_id("dl-span").unwrap().0;
    assert_eq!(
        doc.node_download_attr(dl_span).as_deref(),
        Some("pkg.zip")
    );
    assert_eq!(doc.node_download_attr(btn_id), None);
    assert_eq!(doc.node_download_attr(usize::MAX), None);
}

#[test]
fn js_security_caps_parse_depth_scope_cleanup_and_script_type_filtering() {
    // Non-JS data blocks and external <script src> must be ignored with 0 console errors
    let html = r#"<html><body>
        <ul id="items"><li>A</li><li>B</li><li>C</li><li>D</li></ul>
        <script type="application/json">{"key": "not executed", "bad": [1, 2]}</script>
        <script type="application/ld+json">{"@context":"https://schema.org"}</script>
        <script type="importmap">{"imports":{}}</script>
        <script src="/external.js">this syntax ( is invalid !!!</script>
        <script type="text/javascript; charset=utf-8">window_ok = 7;</script>
    </body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(
        doc.console_logs().is_empty(),
        "non-JS/src scripts must not emit console errors: {:?}",
        doc.console_logs()
    );
    assert_eq!(doc.eval_js("window_ok").unwrap(), "7");

    // O(N) querySelectorAll :nth-child(2n) still tracks exact 1-based element indices
    assert_eq!(
        doc.eval_js("document.querySelectorAll('#items li:nth-child(2n)').length")
            .unwrap(),
        "2"
    );

    // Array.length OOM / DoS guards
    assert!(doc
        .eval_js("const a = []; a.length = 1 / 0;")
        .unwrap_err()
        .contains("RangeError"));
    assert!(doc
        .eval_js("const a2 = []; a2.length = 1e12;")
        .unwrap_err()
        .contains("RangeError"));
    assert!(doc
        .eval_js("''.repeat(1 / 0)")
        .unwrap_err()
        .contains("RangeError"));

    // replaceAll incremental MAX_JS_STRING_BYTES cap
    assert!(doc
        .eval_js("'a'.repeat(50000).replaceAll('a', 'b'.repeat(50000))")
        .unwrap_err()
        .contains("RangeError"));

    // Parse depth guards: nested template literals & deep unary chains
    let mut nested_tpl = String::from("1");
    for _ in 0..70 {
        nested_tpl = format!("`${{{nested_tpl}}}`");
    }
    assert!(doc.eval_js(&nested_tpl).is_err());
    let deep_unary = format!("{}1", "!".repeat(80));
    assert!(doc.eval_js(&deep_unary).is_err());

    // JSON.parse rejects trailing garbage
    assert!(doc
        .eval_js(r#"JSON.parse("1) garbage")"#)
        .unwrap_err()
        .contains("SyntaxError"));

    // ForOf scope cleanup on error (loop variable must not leak onto env_stack)
    assert!(doc
        .eval_js("for (const leaked of [1, 2]) { throw 'boom'; }")
        .is_err());
    assert_eq!(doc.eval_js("typeof leaked").unwrap(), "undefined");

    // Step-limit exhaustion cannot be swallowed by try/catch/finally
    let uncatchable = doc
        .eval_js("let ran = false; try { while (true) {} } catch (e) { ran = true; } finally { ran = true; }")
        .unwrap_err();
    assert!(uncatchable.contains("step limit"));
    assert_eq!(doc.eval_js("ran").unwrap(), "false");
}
