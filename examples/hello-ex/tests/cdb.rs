#![cfg(windows)]

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

mod host_services;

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

fn run_with_timeout(command: &mut Command, timeout: Duration) -> Result<String, String> {
    // A file avoids filling a pipe while waiting and needs no directory cleanup.
    let mut output = tempfile::tempfile().expect("create CDB output file");
    let mut child = command
        .stdout(output.try_clone().expect("clone CDB output handle"))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("failed to start cdb: {error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("failed waiting for cdb: {error}"))?
        {
            output.rewind().expect("rewind CDB output");
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes).expect("read CDB output");
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if !status.success() {
                return Err(format!("cdb exited with {status}:\n{text}"));
            }
            return Ok(text);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cdb timed out".to_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn load_command(target: &Path, variable: &str, dll: &str) -> String {
    let extension = std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| target.with_file_name(dll));
    assert!(
        extension.is_file(),
        "missing extension DLL: {}",
        extension.display()
    );

    // .load interprets escapes in quoted paths.
    format!(
        ".load \"{}\"",
        extension.to_string_lossy().replace('\\', "\\\\")
    )
}

#[test]
fn loads_extension_and_evaluates_model_members() {
    let Some(cdb) = cdb_path() else {
        eprintln!("skipping cdb integration test: cdb.exe was not found");
        return;
    };

    let target = Path::new(env!("CARGO_BIN_EXE_hello-target"));
    let load = load_command(target, "HELLO_EX_DLL", "hello_ex.dll");
    let evaluate = |commands: &[&str]| {
        run_with_timeout(
            Command::new(&cdb)
                .arg("-c")
                .arg(format!("{load}; {}", commands.join("; ")))
                .arg(target),
            Duration::from_secs(60),
        )
        .unwrap_or_else(|error| panic!("extension evaluation failed: {error}"))
    };

    let output = evaluate(&[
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
        "dx @$curprocess.StackFrames.Count()",
        "dx @$curprocess.Threads.SelectMany(t => t.Stack.Frames).Count()",
        "dx -r0 @$curprocess.TypedPoint,x",
        "dx -r0 @$curprocess.TypedPoint,d",
        "dx -r0 @$curprocess.TypedPoint,o",
        "dx @$curprocess.TypedPoint.Value",
        "dx @$curprocess.TypedPoint.DisplayText",
        "dx @$curprocess.TypedPoint.ComparisonTo42",
        "dx @$curprocess.TypedPoint.IndexedValue",
        "dx @$curprocess.TypedPoint.IteratedSum",
        "dx @$curprocess.TypedPoint.Double()",
        "dx @$curprocess.TypedPoint.Scaled(3)",
        "dx @$curprocess.SharedPoint.Double()",
        "dx @$curprocess.SharedPoint.Value",
        "dx -h -v @$curprocess",
        "dx -h -v @$curprocess.TypedPoint",
        ".unload hello_ex.dll",
        ".echo CHAIN_UNLOADED",
        ".chain",
        ".echo FINISHED",
        "q",
    ]);
    assert!(
        extension_entry(
            between(&output, "CHAIN_LOADED", "CHECK_MEMBERS"),
            "hello_ex"
        )
        .next()
        .is_some(),
        "{output}"
    );
    assert!(
        extension_entry(between(&output, "CHAIN_UNLOADED", "FINISHED"), "hello_ex")
            .next()
            .is_none(),
        "{output}"
    );
    for (expression, expected) in [
        ("@$curprocess.Hello", "Hello from Rust DbgModel"),
        ("@$curprocess.Label", "updated label"),
        ("@$curprocess.Greet()", "Hello from a Rust DbgModel method"),
        ("@$curprocess.Add(2, 3)", "0x5"),
        ("@$curprocess.TypedPoint,x", "SamplePoint(0x2a)"),
        ("@$curprocess.TypedPoint,d", "SamplePoint(42)"),
        ("@$curprocess.TypedPoint,o", "SamplePoint(0o52)"),
        ("@$curprocess.TypedPoint.Value", "0x2a"),
        ("@$curprocess.TypedPoint.DisplayText", "SamplePoint(42)"),
        ("@$curprocess.TypedPoint.ComparisonTo42", "0:true"),
        ("@$curprocess.TypedPoint.IndexedValue", "0x2a"),
        ("@$curprocess.TypedPoint.IteratedSum", "0x7e"),
        ("@$curprocess.TypedPoint.Double()", "0x54"),
        ("@$curprocess.TypedPoint.Scaled(3)", "0x7e"),
        ("@$curprocess.SharedPoint.Double()", "0x54"),
        ("@$curprocess.SharedPoint.Value", "0x54"),
    ] {
        assert!(
            results(&output, expression).any(|actual| actual == expected),
            "expected {expression}: {expected}\n{output}"
        );
    }
    for (method, help) in [
        (
            "Add",
            "[Add(Left, Right) - Adds two unsigned integers and reports an error on overflow.]",
        ),
        (
            "Double",
            "[Double() - Doubles the stored value and returns it.]",
        ),
        (
            "Scaled",
            "[Scaled(Factor) - Returns the value multiplied by the given factor.]",
        ),
        ("Greet", "[Greet()]"),
    ] {
        assert!(
            output.lines().any(|line| {
                line.split_whitespace().next() == Some(method) && line.trim_end().ends_with(help)
            }),
            "expected {method} help: {help}\n{output}"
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

    let frames = results(&output, "@$curprocess.StackFrames.Count()").next();
    assert!(
        frames.is_some_and(|value| value.starts_with("0x") && value != "0x0"),
        "{output}"
    );
    assert_eq!(
        frames,
        results(
            &output,
            "@$curprocess.Threads.SelectMany(t => t.Stack.Frames).Count()"
        )
        .next(),
        "{output}"
    );

    let output = evaluate(&[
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
    ]);
    assert!(
        extension_entry(
            between(&output, "CHAIN_PENDING", "CHECK_DETACHED"),
            "hello_ex"
        )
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
        extension_entry(between(&output, "CHAIN_RELEASED", "FINISHED"), "hello_ex")
            .next()
            .is_none(),
        "{output}"
    );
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

fn extension_entry<'a>(chain: &'a str, extension: &str) -> impl Iterator<Item = &'a str> {
    let (_, entries) = chain
        .split_once("Extension DLL chain:")
        .expect("expected .chain output");
    let mut lines = entries.lines();
    let dll = format!("{extension}.dll");
    let entry = lines.find(|line| {
        line.trim_start().split_once(": ").is_some_and(|(name, _)| {
            name.eq_ignore_ascii_case(extension)
                || name
                    .rsplit('\\')
                    .next()
                    .is_some_and(|file| file.eq_ignore_ascii_case(&dll))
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
