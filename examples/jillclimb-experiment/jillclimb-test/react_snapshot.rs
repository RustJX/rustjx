//! Runs a RustJX server bundle in jillclimb, snapshots the realm after the
//! bundle has initialised, restores it once per render and compares the HTML
//! with the strings Node's V8 produced.
#![forbid(unsafe_code)]
#![cfg(test)]

use std::time::Instant;

use jillclimb::{CompileOptions, Policy, Realm, Value, compile};
use jillclimb_host::{Local, run};
use jillclimb_snapshot_examples::{Encoding, Output};

const BUNDLE: &str = include_str!("server.js");
const CASES: &str = include_str!("cases.js");

#[test]
fn restored_realms_render_the_same_html_as_v8() {
    let policy = Policy::default();
    let compile_script = |text: &str| {
        run(compile(&Local, text, CompileOptions::default(), &policy)).unwrap()
    };

    let realm = Realm::new(&Local, &policy);
    let start = Instant::now();
    run(realm.execute(&compile_script(BUNDLE))).unwrap();
    println!("bundle init: {:?}", start.elapsed());

    let start = Instant::now();
    let mut snapshot = Output::new(Encoding::Varint);
    let checkpoint = realm.snapshot(&mut snapshot).unwrap();
    println!("snapshot: {:?}, {} bytes", start.elapsed(), snapshot.bytes().len());

    let count = match run(realm.execute(&compile_script(&format!("({CASES}).length")))).unwrap() {
        Value::Number(n) => n as usize,
        other => panic!("unexpected length {other:?}"),
    };
    assert!(count >= 3);

    for round in 0..2 {
        for index in 0..count {
            let start = Instant::now();
            let restored =
                run(Realm::restore(&Local, &policy, &checkpoint, &mut snapshot.input())).unwrap();
            let restore = start.elapsed();
            // The realm compares inside, so no string has to cross the host boundary.
            let check = compile_script(&format!(
                "(function (c) {{ return rustjxRender(c.input) === c.expected; }})(({CASES})[{index}])"
            ));
            let start = Instant::now();
            let equal = run(restored.execute(&check)).unwrap();
            println!(
                "round {round} case {index}: restore {restore:?}, render and compare {:?}",
                start.elapsed()
            );
            assert_eq!(equal, Value::Boolean(true), "case {index} differs from V8");
        }
    }
}
