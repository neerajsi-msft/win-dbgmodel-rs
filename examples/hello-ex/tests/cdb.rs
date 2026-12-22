#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn cdb_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CDB") {
        let path = PathBuf::from(path);
        assert!(
            path.is_file(),
            "CDB does not point to a file: {}",
            path.display()
        );
        return Some(std::fs::canonicalize(path).expect("resolve CDB path"));
    }

    let path = PathBuf::from(r"C:\Debuggers\cdb.exe");
    if path.is_file() {
        return Some(path);
    }

    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|directory| directory.join("cdb.exe"))
            .find(|candidate| candidate.is_file())
    })
}

fn run_with_timeout(command: &mut Command, timeout: Duration) -> Result<(), String> {
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("failed to start cdb: {error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("failed waiting for cdb: {error}"))?
        {
            if status.success() {
                return Ok(());
            }
            return Err(format!("cdb exited with {status}"));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cdb timed out".to_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn dll_path(test_exe: &Path) -> PathBuf {
    test_exe
        .parent()
        .and_then(Path::parent)
        .expect("integration test executable should be under target\\debug\\deps")
        .join("hello_ex.dll")
}

#[test]
fn loads_extension_and_evaluates_model_members() {
    let Some(cdb) = cdb_path() else {
        eprintln!("skipping cdb integration test: cdb.exe was not found");
        return;
    };

    let test_exe = std::env::current_exe().expect("test executable path");
    let extension = dll_path(&test_exe);
    assert!(
        extension.is_file(),
        "missing extension DLL: {}",
        extension.display()
    );

    let target = env!("CARGO_BIN_EXE_hello-target");
    let temp = tempfile::tempdir().expect("create scoped test directory");
    // Gallery helpers can outlive CDB and keep their inherited working
    // directory open. Keep that directory separate from the dump directory.
    let working_dir = temp.path().parent().expect("temporary directory parent");
    let dump = temp.path().join("target.dmp");
    let dump_log = temp.path().join("create-dump.log");

    // CDB launches the test process with its own environment. Keep unrelated
    // developer or CI variables out of even a minimal dump.
    let mut command = Command::new(&cdb);
    command.env_clear().current_dir(working_dir);
    for name in ["TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        command.env(name, temp.path());
    }
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    run_with_timeout(
        command
            .arg("-logo")
            .arg(&dump_log)
            .arg("-c")
            .arg(format!(".dump /m \"{}\"; q", dump.display()))
            .arg(target),
        Duration::from_secs(60),
    )
    .unwrap_or_else(|error| panic!("dump creation failed: {error}"));
    assert!(dump.is_file(), "cdb did not create {}", dump.display());

    // Unlike .dump, .load interprets escapes in quoted paths.
    let load = format!(
        ".load \"{}\"",
        extension.to_string_lossy().replace('\\', "\\\\")
    );
    let evaluate = |name: &str, commands: &[&str]| {
        let log = temp.path().join(name);
        run_with_timeout(
            Command::new(&cdb)
                .current_dir(working_dir)
                .arg("-z")
                .arg(&dump)
                .arg("-logo")
                .arg(&log)
                .arg("-c")
                .arg(format!("{load}; {}", commands.join("; "))),
            Duration::from_secs(60),
        )
        .unwrap_or_else(|error| panic!("extension evaluation failed: {error}"));
        std::fs::read_to_string(log).expect("read cdb output")
    };

    let output = evaluate(
        "evaluate-extension.log",
        &[
            ".echo CHAIN_LOADED",
            ".chain",
            ".echo CHECK_MEMBERS",
            "dx @$curprocess.Hello",
            "dx @$curprocess.Label = \"updated label\"",
            "dx @$curprocess.Label",
            "dx @$curprocess.Greet()",
            "dx @$curprocess.Add(2, 3)",
            "dx @$curprocess.Add(0xffffffffffffffffULL, 1)",
            "dx @$curprocess.ThreadCount()",
            "dx @$curprocess.TypedPoint.Value",
            "dx @$curprocess.TypedPoint.DisplayText",
            "dx @$curprocess.TypedPoint.ComparisonTo42",
            "dx @$curprocess.TypedPoint.IndexedValue",
            "dx @$curprocess.TypedPoint.IteratedSum",
            "dx @$curprocess.TypedPoint.Double()",
            "dx @$curprocess.TypedPoint.Scaled(3)",
            ".unload hello_ex.dll",
            ".echo CHAIN_UNLOADED",
            ".chain",
            ".echo FINISHED",
            "q",
        ],
    );
    assert!(
        extension_entry(between(&output, "CHAIN_LOADED", "CHECK_MEMBERS"))
            .next()
            .is_some(),
        "{output}"
    );
    assert!(
        extension_entry(between(&output, "CHAIN_UNLOADED", "FINISHED"))
            .next()
            .is_none(),
        "{output}"
    );
    for (expression, expected) in [
        ("@$curprocess.Hello", "Hello from Rust DbgModel"),
        ("@$curprocess.Label", "updated label"),
        ("@$curprocess.Greet()", "Hello from a Rust DbgModel method"),
        ("@$curprocess.Add(2, 3)", "0x5"),
        ("@$curprocess.TypedPoint.Value", "0x2a"),
        ("@$curprocess.TypedPoint.DisplayText", "SamplePoint(42)"),
        ("@$curprocess.TypedPoint.ComparisonTo42", "0:true"),
        ("@$curprocess.TypedPoint.IndexedValue", "0x2a"),
        ("@$curprocess.TypedPoint.IteratedSum", "0x7e"),
        ("@$curprocess.TypedPoint.Double()", "0x54"),
        ("@$curprocess.TypedPoint.Scaled(3)", "0x7e"),
    ] {
        assert!(
            results(&output, expression).any(|actual| actual == expected),
            "expected {expression}: {expected}\n{output}"
        );
    }
    assert!(
        output
            .lines()
            .any(|line| line.trim() == "Error: Add overflowed"),
        "{output}"
    );
    assert!(
        results(&output, "@$curprocess.ThreadCount()").any(|result| {
            result
                .strip_prefix("0x")
                .and_then(|n| u64::from_str_radix(n, 16).ok())
                .is_some_and(|n| n > 0)
        }),
        "{output}"
    );

    let output = evaluate(
        "retained-object.log",
        &[
            "dx @$point = @$curprocess.TypedPoint",
            ".unload hello_ex.dll",
            ".echo CHAIN_PENDING",
            ".chain",
            ".echo CHECK_DETACHED",
            "dx @$curprocess.Hello",
            "dx @$point.Value",
            // DbgEng may only reevaluate pending unloads on another unload command.
            "dx @$point = 0",
            ".unload hello_ex.dll",
            ".echo CHAIN_RELEASED",
            ".chain",
            ".echo FINISHED",
            "q",
        ],
    );
    assert!(
        extension_entry(between(&output, "CHAIN_PENDING", "CHECK_DETACHED"))
            .any(|line| line.to_ascii_lowercase().contains("pending unload")),
        "{output}"
    );
    let detached = between(&output, "CHECK_DETACHED", "CHAIN_RELEASED");
    assert!(
        detached
            .lines()
            .any(|line| line.starts_with("Error:") && line.contains("'Hello'")),
        "{output}"
    );
    assert!(
        results(detached, "@$point.Value").any(|value| value == "0x2a"),
        "{output}"
    );
    assert!(
        extension_entry(between(&output, "CHAIN_RELEASED", "FINISHED"))
            .next()
            .is_none(),
        "{output}"
    );
    temp.close().expect("remove scoped test directory");
}

fn between<'a>(output: &'a str, start: &str, end: &str) -> &'a str {
    let marker_offset = |text: &str, marker: &str| {
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if line.trim() == marker {
                return (offset, line.len());
            }
            offset += line.len();
        }
        panic!("missing diagnostic marker {marker}:\n{output}");
    };
    let (offset, length) = marker_offset(output, start);
    let tail = &output[offset + length..];
    &tail[..marker_offset(tail, end).0]
}

fn extension_entry(chain: &str) -> impl Iterator<Item = &str> {
    let (_, entries) = chain
        .split_once("Extension DLL chain:")
        .expect("expected .chain output");
    let mut lines = entries.lines();
    let entry = lines.find(|line| {
        line.trim_start().split_once(": ").is_some_and(|(name, _)| {
            name.eq_ignore_ascii_case("hello_ex")
                || name
                    .rsplit('\\')
                    .next()
                    .is_some_and(|file| file.eq_ignore_ascii_case("hello_ex.dll"))
        })
    });
    entry
        .into_iter()
        .chain(lines.take_while(|line| line.trim_start().starts_with('[')))
}

fn results<'a>(output: &'a str, expression: &'a str) -> impl Iterator<Item = &'a str> {
    output.lines().filter_map(move |line| {
        let rest = line.trim_start().strip_prefix(expression)?;
        rest.trim_start().strip_prefix(':').map(str::trim)
    })
}
