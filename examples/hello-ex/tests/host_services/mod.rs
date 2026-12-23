use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::{between, cdb_path, extension_entry, load_command, results, run_with_timeout};

// Redirected console output uses the local code page. CDB's Unicode log
// preserves both the literal output and the dump name.
fn evaluate(command: &mut Command, log: &Path) -> String {
    let console = run_with_timeout(command, Duration::from_secs(60)).unwrap();
    let bytes = fs::read(log).unwrap_or_else(|error| panic!("{error}\n{console}"));
    let (pairs, remainder) = bytes.as_chunks::<2>();
    assert!(remainder.is_empty(), "truncated CDB log\n{console}");
    let words = pairs
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    String::from_utf16(&words).unwrap().replace("\r\n", "\n")
}

#[test]
fn host_services_in_live_and_dump_sessions() {
    let Some(cdb) = cdb_path() else {
        eprintln!("skipping host services: cdb.exe was not found");
        return;
    };
    let target = Path::new(env!("CARGO_BIN_EXE_hello-target"));
    let load = load_command(target, "HOST_SERVICES_DLL", "host_services.dll");
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("target.dmp");
    let second = temp.path().join("copy-\u{03bb}.dmp");
    let run = |commands: &[&str], targets: &[&Path]| {
        let log = temp.path().join("debugger.log");
        let mut command = Command::new(&cdb);
        command
            .arg("-y")
            .arg(target.parent().unwrap())
            .arg("-logou")
            .arg(&log)
            .arg("-c")
            .arg(format!("{load}; {}; q", commands.join("; ")));
        if targets.is_empty() {
            command.arg(target);
        } else {
            for dump in targets {
                command.arg("-z").arg(dump);
            }
        }
        evaluate(&mut command, &log)
    };

    let live = run(
        &[
            "dx @$cursession.TargetKind",
            "dx @$cursession.DumpPath()",
            "dx -h -v @$cursession.Report",
            "dx @$cursession.Report.Index()",
            "dx @$cursession.Report.Index(true)",
            "dx @$cursession.Report.Index(true, \"test\")",
            "dx @$cursession.Report.Index(true, \"test\", 0)",
            "dx @$cursession.Report.Index(true, @$cursession)",
            ".echo CHECK_REPORT",
            "dx -r1 @$cursession.Report",
            ".echo NATIVE_THREADS",
            "~",
            ".echo WALK_THREADS",
            "dx @$cursession.PrintThreadIds()",
            "dx @$cursession.ThreadIds.SequenceEqual(@$curprocess.Threads.Select(t => t.Id))",
            "dx @$rust_host_probe(1)",
            "!rust_host_probe 1, 2",
            "dx @$held = @$rust_host_probe",
            "dx @$held(1, 2, 3)",
            "dx @$cursession.AliasCalls",
            ".echo BEFORE_SYMBOLS",
            "dx @$cursession.FixturePdb()",
            "ld hello_target",
            ".echo AFTER_SYMBOLS",
            "dx @$cursession.FixturePdb()",
            "!lmi hello_target",
            ".unload host_services.dll",
            ".echo CHAIN_PENDING",
            ".chain",
            ".echo CHECK_REMOVAL",
            "dx @$rust_host_probe()",
            "!rust_host_probe",
            ".echo CHECK_RETAINED",
            "dx @$held(1, 2, 3)",
            "dx @$held = 0",
            ".unload host_services.dll",
            ".echo CHAIN_RELEASED",
            ".chain",
            ".echo REMOVED",
            &format!(".dump /m \"{}\"", first.display()),
        ],
        &[],
    );
    assert!(
        live.lines().any(|line| {
            line.split_whitespace().next() == Some("Index")
                && line
                    .trim_end()
                    .ends_with("[Index([Force], [Path]) - Shows the supplied options.]")
        }),
        "{live}"
    );
    assert!(
        live.contains("Error: Index expects 0 to 2 argument(s) but received 3"),
        "{live}"
    );
    assert!(live.contains("Error: Index argument 1:"), "{live}");
    let report = between(&live, "CHECK_REPORT", "NATIVE_THREADS");
    assert!(
        results(report, "Detail").any(|value| value.contains("detail unavailable")),
        "{report}"
    );
    assert_eq!(results(report, "Count").next(), Some("0x2a"), "{report}");
    assert!(
        results(report, "Unavailable").any(|value| value.contains("getter failed")),
        "{report}"
    );
    let mut native = between(&live, "NATIVE_THREADS", "WALK_THREADS")
        .lines()
        .filter_map(|line| line.split_once("Id: "))
        .map(|(_, rest)| {
            let (_, tid) = rest
                .split_whitespace()
                .next()
                .unwrap()
                .split_once('.')
                .unwrap();
            u64::from_str_radix(tid, 16).unwrap()
        })
        .collect::<Vec<_>>();
    let mut walked = results(&live, "walked thread")
        .map(|tid| u64::from_str_radix(tid, 16).unwrap())
        .collect::<Vec<_>>();
    native.sort_unstable();
    walked.sort_unstable();
    assert!(!native.is_empty(), "{live}");
    assert_eq!(walked, native, "{live}");
    assert_eq!(
        results(&live, "@$cursession.PrintThreadIds()").next(),
        Some(format!("{:#x}", native.len()).as_str()),
        "{live}"
    );
    for (expression, expected) in [
        ("@$cursession.TargetKind", "Live"),
        ("@$cursession.DumpPath()", "none"),
        ("@$cursession.Report.Index()", "false:default"),
        ("@$cursession.Report.Index(true)", "true:default"),
        ("@$cursession.Report.Index(true, \"test\")", "true:test"),
        (
            "@$cursession.ThreadIds.SequenceEqual(@$curprocess.Threads.Select(t => t.Id))",
            "true",
        ),
        ("@$rust_host_probe(1)", "0x1"),
        ("@$rust_host_probe(1, 2)", "0x2"),
        ("@$held(1, 2, 3)", "0x3"),
        ("@$cursession.AliasCalls", "0x3"),
    ] {
        assert!(
            results(&live, expression).any(|value| value == expected),
            "{live}"
        );
    }
    assert_eq!(
        live.matches("literal 100% %s %p <b>text</b>\nsecond line \u{03bb}\n")
            .count(),
        3,
        "{live}"
    );
    assert!(
        extension_entry(
            between(&live, "CHAIN_PENDING", "CHECK_REMOVAL"),
            "host_services"
        )
        .any(|line| line.to_ascii_lowercase().contains("pending unload")),
        "{live}"
    );
    let removed = between(&live, "CHECK_REMOVAL", "CHECK_RETAINED");
    assert!(
        removed.contains("Use of undefined variable")
            && removed.contains("No export rust_host_probe found"),
        "{removed}"
    );
    let retained = between(&live, "CHECK_RETAINED", "CHAIN_RELEASED");
    assert!(
        retained
            .lines()
            .any(|line| line.trim() == "Error: extension state is no longer available"),
        "{retained}"
    );
    assert!(
        extension_entry(between(&live, "CHAIN_RELEASED", "REMOVED"), "host_services")
            .next()
            .is_none(),
        "{live}"
    );

    let before = between(&live, "BEFORE_SYMBOLS", "AFTER_SYMBOLS");
    assert_eq!(
        results(before, "@$cursession.FixturePdb()").next(),
        Some("unavailable"),
        "{live}"
    );
    let loaded = between(&live, "AFTER_SYMBOLS", "CHECK_REMOVAL");
    let identity = results(loaded, "@$cursession.FixturePdb()")
        .next()
        .expect(loaded);
    let mut parts = identity.split(':');
    let guid = parts.next().unwrap();
    // The fixture's image records the GUID and age of the matching PDB.
    assert!(loaded.contains(&format!("GUID: {{{guid}}}")), "{loaded}");
    let age = parts.next().unwrap().parse::<u32>().unwrap();
    assert!(loaded.contains(&format!("Age: {age}, Pdb:")), "{loaded}");
    assert_eq!(parts.next(), Some("false"));

    // Identical images and bases in different sessions catch accidental
    // use of the active target when looking up the saved module.
    fs::copy(&first, &second).unwrap_or_else(|err| panic!("{err}\n{live}"));
    let dumps = run(
        &[
            "dx @$cursession.TargetKind",
            "dx @$cursession.DumpPath()",
            "ld hello_target",
            "dx @$cursession.FixturePdb()",
            "dx @$saved = @$cursession.ProcessContext()",
            "g",
            "dx @$cursession.Lookup(@$saved)",
            "dx @$cursession.DumpPath()",
        ],
        &[&first, &second],
    );
    assert_eq!(
        results(&dumps, "@$cursession.TargetKind").next(),
        Some("Dump"),
        "{dumps}"
    );
    assert_eq!(
        results(&dumps, "@$cursession.FixturePdb()").next(),
        Some(identity),
        "{dumps}"
    );
    assert_eq!(
        results(&dumps, "@$cursession.Lookup(@$saved)").next(),
        Some("module=true type=true object=true rejected=true unchanged=true"),
        "{dumps}"
    );
    let paths = results(&dumps, "@$cursession.DumpPath()")
        .map(Path::new)
        .collect::<Vec<_>>();
    assert_eq!(paths, [first, second], "{dumps}");
    temp.close().unwrap();
}
