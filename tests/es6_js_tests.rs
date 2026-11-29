use uranium_238::engine::PageDocument;

fn new_doc(script: &str) -> PageDocument {
    let html = format!("<!DOCTYPE html><html><body><script>{script}</script></body></html>");
    let doc = PageDocument::render_page(&html, "https://example.test/page", 800.0, 600.0);
    assert!(
        doc.console_logs().is_empty(),
        "unexpected console logs: {:?}",
        doc.console_logs()
    );
    doc
}

#[test]
fn class_extends_super_getters_setters_fields_static_and_instanceof() {
    let mut doc = new_doc(
        r#"
        function makeBase(tag) {
            return class Animal {
                kind = tag;
                energy = 10;
                static total = 0;
                static _prefix = "A";
                static get prefix() { return this._prefix; }
                static set prefix(v) { this._prefix = v; }
                static bump() {
                    this.total += 1;
                    return this.total;
                }
                constructor(name) {
                    this.name = name;
                    Animal.bump();
                }
                get label() { return `${this.kind}:${this.name}`; }
                set energyBoost(v) { this.energy += v; }
                speak() { return `${this.name}:sound`; }
            };
        }
        const Animal = makeBase("mammal");
        class Dog extends Animal {
            legs = 4;
            constructor(name, breed = "mixed") {
                super(name);
                this.breed = breed;
                this.postInit = this.legs + 1;
            }
            speak() {
                const arrow = () => super.speak() + ":woof";
                return arrow();
            }
            getLabelViaArrow() {
                const fn = () => this.label;
                return fn();
            }
            static info() { return super.prefix + ":" + super.bump(); }
        }
        class Puppy extends Dog {
            cute = true;
            speak() { return super.speak() + "!"; }
        }

        const p = new Puppy("Rex", "Corgi");
        p.energyBoost = 5;
        Animal.prefix = "ANIMAL";

        const NamedExpr = class InnerName {
            static who() { return InnerName.name; }
        };

        function Point(x, y) {
            this.x = x;
            this.y = y;
        }
        const pt = new Point(3, 4);

        const keys = Object.keys(p);
        const vals = Object.values(p);
        const entries = Object.entries(p);
        const forInKeys = [];
        for (const k in p) { forInKeys.push(k); }
    "#,
    );

    assert_eq!(doc.eval_js("typeof Animal").unwrap(), "function");
    assert_eq!(doc.eval_js("typeof p").unwrap(), "object");
    assert_eq!(doc.eval_js("Animal.name").unwrap(), "Animal");
    assert_eq!(doc.eval_js("p.speak()").unwrap(), "Rex:sound:woof!");
    assert_eq!(doc.eval_js("p.label").unwrap(), "mammal:Rex");
    assert_eq!(doc.eval_js("p.getLabelViaArrow()").unwrap(), "mammal:Rex");
    assert_eq!(doc.eval_js("p.energy").unwrap(), "15");
    assert_eq!(doc.eval_js("p.legs + ':' + p.postInit + ':' + p.cute").unwrap(), "4:5:true");
    assert_eq!(doc.eval_js("Dog.info()").unwrap(), "ANIMAL:2");
    assert_eq!(doc.eval_js("NamedExpr.who() + ':' + typeof InnerName").unwrap(), "InnerName:undefined");
    assert_eq!(doc.eval_js("pt.x + ':' + pt.y").unwrap(), "3:4");

    // instanceof checks
    assert_eq!(
        doc.eval_js("[p instanceof Puppy, p instanceof Dog, p instanceof Animal, p instanceof Object, p instanceof Point].join(',')").unwrap(),
        "true,true,true,true,false"
    );
    assert_eq!(
        doc.eval_js("[pt instanceof Point, pt instanceof Object, pt instanceof Animal].join(',')").unwrap(),
        "true,true,false"
    );
    assert_eq!(
        doc.eval_js("[[] instanceof Array, new Map() instanceof Map, new Set() instanceof Set, /abc/ instanceof RegExp, Promise.resolve(1) instanceof Promise, new URL('https://x.test') instanceof URL, new URLSearchParams('a=1') instanceof URLSearchParams, new Event('click') instanceof Event, [] instanceof Object, 42 instanceof Object, 's' instanceof Object, null instanceof Object].join(',')").unwrap(),
        "true,true,true,true,true,true,true,true,true,false,false,false"
    );

    // Instance in `in`, `for..in`, Object.keys/values/entries, JSON.stringify, spread
    assert_eq!(
        doc.eval_js("['name' in p, 'speak' in p, 'label' in p, 'missing' in p, 'info' in Dog, 'bump' in Dog].join(',')").unwrap(),
        "true,true,true,false,true,true"
    );
    assert_eq!(doc.eval_js("keys.includes('name') && keys.includes('cute') && !keys.includes('speak')").unwrap(), "true");
    assert_eq!(doc.eval_js("forInKeys.join(',') === keys.join(',')").unwrap(), "true");
    assert_eq!(doc.eval_js("vals.length === keys.length && entries.length === keys.length").unwrap(), "true");
    assert_eq!(doc.eval_js("JSON.stringify(pt)").unwrap(), r#"{"x":3,"y":4}"#);
    assert_eq!(doc.eval_js("({ ...pt, z: 5 }).x + ':' + ({ ...pt, z: 5 }).z").unwrap(), "3:5");

    // Circular instance JSON check & calling class without new
    assert!(doc.eval_js("const cy = new Point(1, 2); cy.self = cy; JSON.stringify(cy);").unwrap_err().contains("circular"));
    assert!(doc.eval_js("Dog('bad')").unwrap_err().contains("new"));
}

#[test]
fn map_set_same_value_zero_iteration_and_object_helpers() {
    let mut doc = new_doc(
        r#"
        const kObj1 = { id: 1 };
        const kObj2 = { id: 1 };
        const m = new Map([["a", 1], ["b", 2]]);
        m.set("a", 10).set(NaN, "nan").set(-0, "zero").set(kObj1, "obj1");

        const mEntries = [];
        for (const [k, v] of m) {
            mEntries.push(`${String(k)}=${v}`);
        }
        const mForEach = [];
        m.forEach((v, k) => mForEach.push(`${String(k)}:${v}`));

        const s = new Set([1, 2, 2, NaN, NaN, -0, +0, kObj1, kObj2]);
        s.add(3).add(3);
        const sForEach = [];
        s.forEach(v => sForEach.push(String(v)));

        const target = { a: 1, b: 2 };
        const assigned = Object.assign(target, null, undefined, { b: 20, c: 30 }, { c: 300 });
        const fromArr = Object.fromEntries([["x", 1], ["y", 2], ["x", 9]]);
        const fromMap = Object.fromEntries(new Map([["k1", "v1"], ["k2", "v2"]]));
    "#,
    );

    assert_eq!(doc.eval_js("typeof Map + ':' + typeof Set + ':' + typeof m + ':' + typeof s").unwrap(), "function:function:object:object");
    assert_eq!(doc.eval_js("m.size").unwrap(), "5");
    assert_eq!(doc.eval_js("m.get('a') + ':' + m.get(NaN) + ':' + m.get(+0) + ':' + m.get(kObj1) + ':' + String(m.get(kObj2))").unwrap(), "10:nan:zero:obj1:undefined");
    assert_eq!(doc.eval_js("m.has(NaN) + ':' + m.has(0) + ':' + m.has(kObj2)").unwrap(), "true:true:false");
    assert_eq!(doc.eval_js("mEntries.join(',')").unwrap(), "a=10,b=2,NaN=nan,0=zero,[object Object]=obj1");
    assert_eq!(doc.eval_js("mForEach.join(',')").unwrap(), "a:10,b:2,NaN:nan,0:zero,[object Object]:obj1");
    assert_eq!(doc.eval_js("[...m.keys()].length + ':' + [...m.values()].length + ':' + [...m.entries()].length").unwrap(), "5:5:5");
    assert_eq!(doc.eval_js("Array.from(m).length").unwrap(), "5");
    assert_eq!(doc.eval_js("m.delete(NaN) + ':' + m.delete(NaN) + ':' + m.size").unwrap(), "true:false:4");
    assert_eq!(doc.eval_js("m.clear(); m.size").unwrap(), "0");

    assert_eq!(doc.eval_js("s.size").unwrap(), "7");
    assert_eq!(doc.eval_js("s.has(NaN) + ':' + s.has(+0) + ':' + s.has(kObj1) + ':' + s.has(kObj2)").unwrap(), "true:true:true:true");
    assert_eq!(doc.eval_js("sForEach.join(',')").unwrap(), "1,2,NaN,0,[object Object],[object Object],3");
    assert_eq!(doc.eval_js("[...s].length + ':' + Array.from(new Set([2, 4]), x => x * 10).join(',')").unwrap(), "7:20,40");
    assert_eq!(doc.eval_js("[...s.entries()].length + ':' + s.delete(2) + ':' + s.size").unwrap(), "7:true:6");
    assert_eq!(doc.eval_js("s.clear(); s.size").unwrap(), "0");

    assert_eq!(doc.eval_js("assigned === target && target.a === 1 && target.b === 20 && target.c === 300").unwrap(), "true");
    assert_eq!(doc.eval_js("fromArr.x + ':' + fromArr.y + ':' + fromMap.k1 + ':' + fromMap.k2").unwrap(), "9:2:v1:v2");
}

#[test]
fn destructuring_spread_rest_and_default_params() {
    let mut doc = new_doc(
        r#"
        const [a0, , a2 = 99, ...aRest] = [1, 2, undefined, 4, 5];
        const [s0, ...sRest] = new Set([10, 20, 30]);
        const [c0, c1] = "hi";

        const dyn = "dynKey";
        const src = { x: 1, y: undefined, nested: { z: 42 }, dynKey: "hello", extra: 7 };
        const { x, y = 2, nested: { z }, [dyn]: dVal, ...oRest } = src;

        let sw1 = "A", sw2 = "B";
        [sw1, sw2] = [sw2, sw1];

        let head, tail;
        [head, ...tail] = [100, 200, 300];

        const box = { v: 0 };
        const arrT = [0];
        let defHit = 0;
        ({ a: box.v, b: arrT[0] = 55, c: defHit = 77 } = { a: 11, b: undefined });

        const list = [{ id: 1, val: 10 }, { id: 2 }];
        const loopRes = [];
        for (const { id, val = 99 } of list) {
            loopRes.push(`${id}=${val}`);
        }
        const closures = [];
        for (const [k, v] of new Map([["m", 1], ["n", 2]])) {
            closures.push(() => `${k}:${v}`);
        }
        let fk, fv;
        const rawPairs = [];
        for ([fk, fv] of [[7, 8], [9, 10]]) {
            rawPairs.push(fk + fv);
        }

        const mergedArr = [0, ...[1, 2], ...new Set([3, 4]), ..."xy"];
        const kComp = "comp";
        const mergedObj = { ...{ a: 1, b: 2 }, [kComp]: 9, ...{ b: 20, c: 3 }, k: 99, [kComp + "Fn"](n) { return n + 1; } };

        function sumWith(base = 10, mult = base * 2, ...rest) {
            let s = base + mult;
            for (const r of rest) s += r;
            return s;
        }
        const arrowDef = (a = 1, ...r) => a + r.length;
        const arrowObj = ({ x = 3, y = 4 } = {}) => x * y;
        const arrowArr = ([h, ...t]) => h + ":" + t.join("-");
        const maxVal = Math.max(...[4, 19, 7], 12);

        class Pair {
            constructor(first = 1, ...others) {
                this.first = first;
                this.others = others;
            }
        }
        const pairInst = new Pair(...[5, 6, 7]);
    "#,
    );

    assert_eq!(doc.eval_js("`${a0}:${a2}:${aRest.join(',')}:${s0}:${sRest.join(',')}:${c0}${c1}`").unwrap(), "1:99:4,5:10:20,30:hi");
    assert_eq!(doc.eval_js("`${x}:${y}:${z}:${dVal}:${JSON.stringify(oRest)}`").unwrap(), r#"1:2:42:hello:{"extra":7}"#);
    assert_eq!(doc.eval_js("`${sw1}:${sw2}:${head}:${tail.join(',')}`").unwrap(), "B:A:100:200,300");
    assert_eq!(doc.eval_js("`${box.v}:${arrT[0]}:${defHit}`").unwrap(), "11:55:77");
    assert_eq!(doc.eval_js("loopRes.join(',')").unwrap(), "1=10,2=99");
    assert_eq!(doc.eval_js("closures.map(f => f()).join(',')").unwrap(), "m:1,n:2");
    assert_eq!(doc.eval_js("rawPairs.join(',') + ':' + fk + ':' + fv").unwrap(), "15,19:9:10");
    assert_eq!(doc.eval_js("mergedArr.join(',')").unwrap(), "0,1,2,3,4,x,y");
    assert_eq!(doc.eval_js("`${mergedObj.a}:${mergedObj.b}:${mergedObj.c}:${mergedObj.comp}:${mergedObj.k}:${mergedObj.compFn(4)}`").unwrap(), "1:20:3:9:99:5");
    assert_eq!(doc.eval_js("`${sumWith()}:${sumWith(0)}:${sumWith(2, undefined, 3, 4)}:${arrowDef(undefined, 9, 8)}:${arrowObj()}:${arrowObj({ x: 5 })}:${arrowArr([10, 20, 30])}`").unwrap(), "30:0:13:3:12:20:10:20-30");
    assert_eq!(doc.eval_js("maxVal + ':' + pairInst.first + ':' + pairInst.others.join(',')").unwrap(), "19:5:6,7");
}

#[test]
fn async_classes_spread_defaults_and_safety_limits() {
    let mut doc = new_doc(
        r#"
        class AsyncBase {
            async fetchNum(x) {
                const v = await Promise.resolve(x);
                return v * 2;
            }
        }
        async function getBase() { return await Promise.resolve(AsyncBase); }

        async function runAll() {
            class AsyncSub extends (await getBase()) {
                static tag = await Promise.resolve("SUB");
                async fetchNum(x = await Promise.resolve(5)) {
                    const b = await super.fetchNum(x);
                    return b + 1;
                }
            }
            const sub = new AsyncSub();
            const v1 = await sub.fetchNum();
            const v2 = await sub.fetchNum(10);

            const spreadArr = [await Promise.resolve(1), ...await Promise.resolve([2, 3]), await Promise.resolve(4)];
            const spreadObj = { [await Promise.resolve("k")]: await Promise.resolve(9), ...await Promise.resolve({ m: 8 }) };

            let p1, p2;
            [p1 = await Promise.resolve(100), p2] = await Promise.resolve([undefined, 200]);

            const arrowAsync = async ({ a, b = await Promise.resolve(7) }, ...rest) => a + b + rest.length;
            const v3 = await arrowAsync({ a: 3 }, 1, 2);

            const mapSum = [];
            for (const [mk, mv] of new Map([["p", 1], ["q", 2]])) {
                mapSum.push(mk + "=" + await Promise.resolve(mv));
            }
            window.__asyncOut = `${AsyncSub.tag}:${v1}:${v2}:${spreadArr.join(',')}:${spreadObj.k}:${spreadObj.m}:${p1}:${p2}:${v3}:${mapSum.join(';')}`;
        }
        runAll();
    "#,
    );

    assert_eq!(
        doc.eval_js("__asyncOut").unwrap(),
        "SUB:11:21:1,2,3,4:9:8:100:200:12:p=1;q=2"
    );

    // Verify MAX_JS_ARRAY_LEN / MAX_JS_STEPS limits remain enforced
    assert!(doc
        .eval_js("const big = 'a'.repeat(70000); [...big];")
        .unwrap_err()
        .contains("RangeError"));
    assert!(doc
        .eval_js("class Inf { spin() { while (true) {} } } new Inf().spin();")
        .unwrap_err()
        .contains("step limit"));
}
