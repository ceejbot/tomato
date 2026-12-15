use std::fs;
use std::io::{ErrorKind, Write};
use std::process::{Child, Command, Stdio};

use tempfile::NamedTempFile;

/// The binary under test. Cargo builds it before running this suite and hands us its
/// path, so each test runs the binary directly instead of going back through `cargo run`.
const TOMATO: &str = env!("CARGO_BIN_EXE_tomato");

/// Give `child` its input and close the pipe.
///
/// A command that fails before it reads its input closes its end of the pipe, and
/// can do so before the write here is made. That is no failure of the test: what
/// the command printed and how it exited are still there to check.
fn feed(child: &mut Child, data: &str) {
    let Some(mut stdin) = child.stdin.take() else {
        return;
    };
    match stdin.write_all(data.as_bytes()) {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => {}
        result => result.expect("Failed to write to stdin"),
    }
}

fn run_tomato_stdin(args: &[&str], stdin_data: &str) -> (String, String, bool) {
    let mut cmd = Command::new(TOMATO)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Failed to spawn tomato process");

    feed(&mut cmd, stdin_data);

    let output = cmd.wait_with_output().expect("Failed to read output");
    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.success(),
    )
}

fn run_tomato(args: &[&str]) -> (String, String, bool) {
    let output = Command::new(TOMATO).args(args).output().expect("Failed to run tomato");

    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.success(),
    )
}

#[test]
fn stdin_get() {
    let toml_data = r#"
[package]
name = "test-package"
version = "1.0.0"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "package.name"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "test-package");
}

#[test]
fn stdin_set() {
    let toml_data = r#"
[package]
name = "test-package"
version = "1.0.0"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["set", "package.name", "new-name"], toml_data);
    assert!(success);
    assert!(stdout.contains("new-name"));
    assert!(stdout.contains("version = \"1.0.0\""));
}

#[test]
fn stdin_rm() {
    let toml_data = r#"
[package]
name = "test-package"
version = "1.0.0"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["rm", "package.name"], toml_data);
    assert!(success);
    assert!(!stdout.contains("name ="));
    assert!(stdout.contains("version = \"1.0.0\""));
}

#[test]
fn rm_of_missing_nested_key_does_not_modify_input() {
    let toml_data = "[package]\nname = \"demo\"\n";

    // Through stdin the whole document comes back, so it must come back unchanged.
    for missing in ["packge.typo", "does.not.exist", "package.nope.deeper"] {
        let (stdout, stderr, success) = run_tomato_stdin(&["rm", missing], toml_data);
        assert!(success, "rm {missing} should be idempotent: {stderr}");
        assert_eq!(
            stdout.trim_end(),
            toml_data.trim_end(),
            "rm {missing} changed the document"
        );
    }

    // And a file on disk must be left byte-for-byte as it was.
    let mut temp_file = NamedTempFile::new().expect("Failed to create temp file");
    temp_file
        .write_all(toml_data.as_bytes())
        .expect("Failed to write to temp file");
    temp_file.flush().expect("Failed to flush temp file");
    let file_path = temp_file.path().to_str().expect("Temp file path should be valid UTF-8");

    let (_stdout, stderr, success) = run_tomato(&["rm", "packge.typo", file_path]);
    assert!(success, "rm of a missing key should be idempotent: {stderr}");
    let after = fs::read_to_string(file_path).expect("Failed to read temp file");
    assert_eq!(after, toml_data);
}

#[test]
fn rm_through_an_invalid_path_fails() {
    let toml_data = r#"
[test]
arr = [1, 2, 3]
s = "str"
"#;

    // `get` on these paths fails, and `rm` must not paper over the same mistakes.
    let (_stdout, stderr, success) = run_tomato_stdin(&["rm", "test.arr[9].x"], toml_data);
    assert!(!success, "rm through an out-of-bounds index should fail");
    assert!(stderr.contains("out of bounds"));

    let (_stdout, stderr, success) = run_tomato_stdin(&["rm", "test.s.b.c"], toml_data);
    assert!(!success, "rm through a string should fail");
    assert!(stderr.contains("Cannot access property 'b' on string value"));

    // A path that is merely absent is still fine.
    let (_stdout, stderr, success) = run_tomato_stdin(&["rm", "test.absent.b.c"], toml_data);
    assert!(success, "rm of an absent path should be idempotent: {stderr}");
}

#[test]
fn stdin_format_json() {
    let toml_data = r#"
[package]
name = "test-package"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "json", "get", "package.name"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "\"test-package\"");
}

#[test]
fn backup_feature() {
    let mut temp_file = NamedTempFile::new().expect("Failed to create temp file");

    let toml_data = r#"
[package]
name = "test-package"
version = "1.0.0"
"#;

    temp_file
        .write_all(toml_data.as_bytes())
        .expect("Failed to write to temp file");
    temp_file.flush().expect("Failed to flush temp file");

    let file_path = temp_file
        .path()
        .to_str()
        .expect("Temp file path should be valid UTF-8")
        .to_string();

    // Run with backup flag
    let (_stdout, _stderr, success) = run_tomato(&["--backup", "set", "package.name", "new-name", &file_path]);
    assert!(success);

    // Check that backup file exists
    let backup_path = format!("{}.bak", file_path);
    assert!(std::path::Path::new(&backup_path).exists(), "Backup file should exist");

    // Check backup content
    let backup_content = fs::read_to_string(&backup_path).expect("Failed to read backup file");
    assert!(
        backup_content.contains("test-package"),
        "Backup should contain original content"
    );

    // Clean up backup file
    fs::remove_file(&backup_path).ok();
}

/// The tests below check how a file is replaced on disk, using Unix file semantics.
#[cfg(unix)]
mod writing_files {
    use std::fs;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;

    use super::run_tomato;

    const ORIGINAL: &str = "[package]\nname = \"before\"\n";
    const UPDATED: &str = "[package]\nname = \"after\"\n";

    fn set_name(path: &std::path::Path) -> (String, bool) {
        let path = path.to_str().expect("temp path should be valid UTF-8");
        let (_stdout, stderr, success) = run_tomato(&["set", "package.name", "after", path]);
        (stderr, success)
    }

    #[test]
    fn a_reader_holding_the_file_open_sees_the_old_contents_whole() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");

        // Someone opens the file, and then tomato rewrites it underneath them.
        let mut reader = fs::File::open(&path).expect("Failed to open test file");
        let (stderr, success) = set_name(&path);
        assert!(success, "{stderr}");

        // The file was replaced, not truncated and rewritten in place, so the open
        // handle still reads the old version in full, never a partial new one.
        let mut seen = String::new();
        reader.read_to_string(&mut seen).expect("Failed to read held file");
        assert_eq!(seen, ORIGINAL);
        assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), UPDATED);
    }

    #[test]
    fn nothing_else_is_left_in_the_directory() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");

        let (stderr, success) = set_name(&path);
        assert!(success, "{stderr}");

        let names: Vec<_> = fs::read_dir(dir.path())
            .expect("Failed to list temp dir")
            .map(|entry| entry.expect("Failed to read dir entry").file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("config.toml")]);
    }

    #[test]
    fn permissions_survive_a_write() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("Failed to chmod test file");

        let (stderr, success) = set_name(&path);
        assert!(success, "{stderr}");

        let mode = fs::metadata(&path)
            .expect("Failed to stat test file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    #[test]
    fn writing_through_a_symlink_updates_the_target_and_keeps_the_link() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let target = dir.path().join("real.toml");
        let link = dir.path().join("link.toml");
        fs::write(&target, ORIGINAL).expect("Failed to write test file");
        std::os::unix::fs::symlink(&target, &link).expect("Failed to create symlink");

        let (stderr, success) = set_name(&link);
        assert!(success, "{stderr}");

        let link_meta = fs::symlink_metadata(&link).expect("Failed to stat link");
        assert!(link_meta.file_type().is_symlink(), "the symlink was replaced by a file");
        assert_eq!(fs::read_to_string(&target).expect("Failed to read target"), UPDATED);
    }

    #[test]
    fn a_read_only_file_is_not_replaced() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).expect("Failed to chmod test file");

        // The directory is writable, so a rename would succeed. The file says no.
        let (stderr, success) = set_name(&path);
        assert!(!success, "a read-only file should not be modified");
        assert!(stderr.contains("Cannot write '"), "{stderr}");
        assert!(stderr.contains("config.toml"), "{stderr}");
        assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), ORIGINAL);
    }

    #[test]
    fn a_command_that_changes_nothing_leaves_the_file_alone() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        let path_str = path.to_str().expect("temp path should be valid UTF-8");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        let inode = fs::metadata(&path).expect("Failed to stat test file").ino();

        for args in [
            vec!["--backup", "rm", "package.missing", path_str],
            vec!["--backup", "set", "package.name", "before", path_str],
        ] {
            let (_stdout, stderr, success) = run_tomato(&args);
            assert!(success, "{stderr}");
            // Replacing a file gives the path a new inode. The same inode means
            // nothing was written.
            let after = fs::metadata(&path).expect("Failed to stat test file").ino();
            assert_eq!(after, inode, "{args:?} replaced the file");
            assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), ORIGINAL);
            assert!(!dir.path().join("config.toml.bak").exists(), "{args:?} made a backup");
        }
    }

    #[test]
    fn a_write_that_fails_leaves_the_last_backup_alone() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        let backup = dir.path().join("config.toml.bak");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        fs::write(&backup, "the last good backup\n").expect("Failed to write backup file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).expect("Failed to chmod test file");

        let path_str = path.to_str().expect("temp path should be valid UTF-8");
        let (_stdout, _stderr, success) = run_tomato(&["--backup", "set", "package.name", "after", path_str]);
        assert!(!success, "a read-only file should not be modified");
        assert_eq!(
            fs::read_to_string(&backup).expect("Failed to read backup file"),
            "the last good backup\n"
        );
    }

    #[test]
    fn another_hard_link_to_the_file_sees_the_edit() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        let other_name = dir.path().join("same-file.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        fs::hard_link(&path, &other_name).expect("Failed to create hard link");

        let (stderr, success) = set_name(&path);
        assert!(success, "{stderr}");

        // Renaming a new file into place would leave the other name on the old one.
        assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), UPDATED);
        assert_eq!(fs::read_to_string(&other_name).expect("Failed to read link"), UPDATED);
    }

    #[test]
    fn the_group_of_the_file_survives_a_write() {
        use std::os::unix::fs::MetadataExt;

        // The test needs a file whose group is not the one a new file in its
        // directory would get. Changing a group takes membership of two groups,
        // but moving a file keeps the group it has: on macOS and the BSDs a file
        // made in /tmp gets that directory's group, which is not the caller's.
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        let elsewhere = std::path::Path::new("/tmp").join(format!("tomato-group-test-{}", std::process::id()));
        fs::write(&elsewhere, ORIGINAL).expect("Failed to write test file");
        if fs::rename(&elsewhere, &path).is_err() {
            fs::remove_file(&elsewhere).ok();
            eprintln!("skipped: /tmp is on another filesystem");
            return;
        }
        let fresh = dir.path().join("fresh.toml");
        fs::write(&fresh, "").expect("Failed to write comparison file");
        let group = fs::metadata(&path).expect("Failed to stat test file").gid();
        if group == fs::metadata(&fresh).expect("Failed to stat comparison file").gid() {
            eprintln!("skipped: every new file here gets the same group");
            return;
        }

        let (stderr, success) = set_name(&path);
        assert!(success, "{stderr}");
        assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), UPDATED);
        assert_eq!(fs::metadata(&path).expect("Failed to stat test file").gid(), group);
    }

    #[test]
    fn extended_attributes_survive_a_write() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        if xattr::set(&path, "user.tomato.note", b"keep me").is_err() {
            eprintln!("skipped: this filesystem has no extended attributes");
            return;
        }

        let (stderr, success) = set_name(&path);
        assert!(success, "{stderr}");
        assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), UPDATED);
        let note = xattr::get(&path, "user.tomato.note").expect("Failed to read attribute");
        assert_eq!(note.as_deref(), Some(b"keep me".as_slice()));
    }

    #[test]
    fn a_writable_file_in_a_read_only_directory_can_still_be_written() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, ORIGINAL).expect("Failed to write test file");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).expect("Failed to chmod temp dir");

        let (stderr, success) = set_name(&path);

        // Restore before asserting so the temp dir can always be cleaned up.
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).expect("Failed to chmod temp dir");
        assert!(success, "{stderr}");
        assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), UPDATED);
    }
}

#[test]
fn missing_key_error() {
    let toml_data = r#"
[package]
name = "test-package"
"#;

    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "package.nonexistent"], toml_data);
    assert!(!success); // get now errors on missing keys
    assert!(stderr.contains("Key 'package.nonexistent' not found in TOML file"));
    assert!(stderr.contains("tomato::key_not_found"));
}

#[test]
fn invalid_toml_error() {
    let invalid_toml = r#"
[package
name = "test-package"
"#;

    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "package.name"], invalid_toml);
    assert!(!success);
    assert!(stderr.contains("TOML parse error") || stderr.contains("unclosed table"));
}

#[test]
fn array_of_tables() {
    let toml_data = r#"
[[servers]]
name = "alpha"
ip = "10.0.0.1"

[[servers]]
name = "beta"
ip = "10.0.0.2"
"#;

    // This returns the entire array of tables
    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "json", "get", "servers"], toml_data);
    assert!(success);
    assert!(stdout.contains("alpha"));
    assert!(stdout.contains("10.0.0.1"));
    assert!(stdout.contains("beta"));
    assert!(stdout.contains("10.0.0.2"));

    // Each table is reachable by index, counting from either end
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "servers[0].name"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "alpha");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "servers[-1].ip"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "10.0.0.2");

    let (stdout, _stderr, success) = run_tomato_stdin(&["keys", "servers[0]"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "ip\nname");

    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "servers[2].name"], toml_data);
    assert!(!success);
    assert!(stderr.contains("Array index 2 is out of bounds"));

    // Keys inside a table can be set, leaving the other tables alone
    let (stdout, _stderr, success) = run_tomato_stdin(&["set", "servers[1].ip", "10.9.9.9"], toml_data);
    assert!(success);
    assert!(stdout.contains("ip = \"10.0.0.1\""));
    assert!(stdout.contains("ip = \"10.9.9.9\""));
    assert!(!stdout.contains("10.0.0.2"));

    // A whole table can be removed
    let (stdout, _stderr, success) = run_tomato_stdin(&["rm", "servers[0]"], toml_data);
    assert!(success);
    assert_eq!(stdout.matches("[[servers]]").count(), 1);
    assert!(stdout.contains("beta"));
    assert!(!stdout.contains("alpha"));

    // But a table cannot be replaced with a plain value
    let (_stdout, stderr, success) = run_tomato_stdin(&["set", "servers[0]", "5"], toml_data);
    assert!(!success);
    assert!(stderr.contains("tomato::table_array_entry"));
}

#[test]
fn deeply_nested_structure() {
    let toml_data = r#"
[a.b.c.d.e]
value = "deeply nested"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "a.b.c.d.e.value"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "deeply nested");
}

#[test]
fn special_characters_in_values() {
    let toml_data = r#"
[test]
multiline = """
Line 1
Line 2
Line 3"""
with_quotes = 'He said "Hello"'
with_newline = "First\nSecond"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.multiline"], toml_data);
    assert!(success);
    assert!(stdout.contains("Line 1"));
    assert!(stdout.contains("Line 2"));
    assert!(stdout.contains("Line 3"));

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.with_quotes"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), r#"He said "Hello""#);
}

#[test]
fn empty_string_value() {
    let toml_data = r#"
[test]
empty = ""
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.empty"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "");

    // Set empty string - tomato outputs '""' with single quotes
    let (stdout, _stderr, success) = run_tomato_stdin(&["set", "test.empty", r#"'""'"#], toml_data);
    assert!(success);
    assert!(stdout.contains(r#"empty = '""'"#));
}

#[test]
fn empty_array() {
    let toml_data = r#"
[test]
empty_array = []
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.empty_array"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "");

    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "json", "get", "test.empty_array"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "[]");
}

#[test]
fn datetime_handling() {
    let toml_data = r#"
[dates]
odt1 = 1979-05-27T07:32:00Z
odt2 = 1979-05-27T00:32:00-07:00
odt3 = 1979-05-27T00:32:00.999999-07:00
ldt1 = 1979-05-27T07:32:00
ldt2 = 1979-05-27T00:32:00.999999
ld1 = 1979-05-27
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "dates.odt1"], toml_data);
    assert!(success);
    assert!(stdout.contains("1979-05-27"));

    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "toml", "get", "dates.ldt2"], toml_data);
    assert!(success);
    assert!(stdout.contains("1979-05-27"));
    assert!(stdout.contains("00:32:00.999999"));

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "dates.ld1"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "1979-05-27");
}

#[test]
fn append_to_array() {
    let toml_data = r#"
[test]
fruits = ["apple", "banana"]
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["append", "test.fruits", "orange"], toml_data);
    assert!(success);
    assert!(stdout.contains("apple"));
    assert!(stdout.contains("banana"));
    assert!(stdout.contains("orange"));
}

#[test]
fn append_creates_new_array() {
    let toml_data = r#"
[test]
value = "something"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["append", "test.new_array", "first"], toml_data);
    assert!(success);
    assert!(stdout.contains(r#"new_array = ["first"]"#));
}

#[test]
fn booleans() {
    let toml_data = r#"
[flags]
enabled = true
disabled = false
"#;

    // Raw format returns 1/0 for booleans
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "flags.enabled"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "1");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "flags.disabled"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "0");

    // TOML format returns true/false
    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "toml", "get", "flags.enabled"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "true");
}

#[test]
fn bash_arrays() {
    let toml_data = r#"
[test]
numbers = [1, 2, 3, 4, 5]
strings = ["foo", "bar", "baz"]
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "test.numbers"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "( 1 2 3 4 5 )");

    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "test.strings"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "( 'foo' 'bar' 'baz' )");
}

/// Run a script in bash with `output` as `$1`, returning its stdout and whether it succeeded.
/// Returns `None` when the `bash` on the PATH is too old for associative arrays (macOS
/// ships 3.2), so the caller can skip instead of failing for an unrelated reason.
fn eval_in_bash(script: &str, output: &str) -> Option<(String, bool)> {
    let modern = Command::new("bash")
        .args(["-c", "(( BASH_VERSINFO[0] >= 4 ))"])
        .status()
        .is_ok_and(|status| status.success());
    if !modern {
        eprintln!("skipping: needs bash 4 or newer on the PATH");
        return None;
    }

    let result = Command::new("bash")
        .args(["-c", script, "eval_in_bash", output])
        .output()
        .expect("Failed to run bash");
    Some((
        String::from_utf8_lossy(&result.stdout).to_string(),
        result.status.success(),
    ))
}

#[test]
fn bash_output_with_nested_values_evals_in_bash() {
    let toml_data = r#"
mixed = [{ a = 1 }, 2, [3, 4], "it's"]

[t]
s = "x y"
arr = [1, 2, 3]
inner = { a = 1 }

[t.sub]
k = "$(touch pwned)"

[[servers]]
name = "alpha"

[[servers]]
name = "beta"
"#;
    // `set -e` so that anything bash rejects while evaluating fails the script.
    let as_array = r#"set -e; eval "v=$1"; printf '%s\n' "${#v[@]}" "${v[@]}""#;
    let as_table = r#"set -e; eval "$1"; for k in s arr inner sub; do printf '%s\n' "${bashval[$k]}"; done"#;

    // An array holding tables and arrays: each nested value is one element, as JSON.
    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "mixed"], toml_data);
    assert!(success);
    let Some((evaled, ok)) = eval_in_bash(as_array, stdout.trim()) else {
        return;
    };
    assert!(ok, "bash rejected: {stdout}");
    assert_eq!(evaled, "4\n{\"a\":1}\n2\n[3,4]\nit's\n");

    // A table holding an array, an inline table, and a sub-table.
    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "t"], toml_data);
    assert!(success);
    let (evaled, ok) = eval_in_bash(as_table, stdout.trim()).expect("bash was modern a moment ago");
    assert!(ok, "bash rejected: {stdout}");
    assert_eq!(evaled, "x y\n[1,2,3]\n{\"a\":1}\n{\"k\":\"$(touch pwned)\"}\n");

    // An array of tables: one JSON object per table.
    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "servers"], toml_data);
    assert!(success);
    let (evaled, ok) = eval_in_bash(as_array, stdout.trim()).expect("bash was modern a moment ago");
    assert!(ok, "bash rejected: {stdout}");
    assert_eq!(evaled, "2\n{\"name\":\"alpha\"}\n{\"name\":\"beta\"}\n");
}

#[test]
fn inline_table_bash_format() {
    let toml_data = r#"
[test]
inline = { name = "test", value = 42, enabled = true }
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "test.inline"], toml_data);
    assert!(success);
    assert!(stdout.contains("declare -A bashval"));
    assert!(stdout.contains("bashval['name']='test'"));
    assert!(stdout.contains("bashval['value']=42"));
    assert!(stdout.contains("bashval['enabled']=1"));
}

#[test]
fn unicode_in_values() {
    let toml_data = r#"
[test]
emoji = "🍅"
chinese = "你好"
arabic = "مرحبا"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.emoji"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "🍅");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.chinese"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "你好");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.arabic"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "مرحبا");
}

#[test]
fn the_points_that_float() {
    let toml_data = r#"
[numbers]
pi = 3.14159
negative = -273.15
scientific = 6.022e23
inf = inf
nan = nan
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "numbers.pi"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "3.14159");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "numbers.negative"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "-273.15");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "numbers.inf"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "inf");
}

#[test]
fn negative_array_indexing() {
    let toml_data = r#"
[test]
fruits = ["apple", "banana", "cherry", "date", "elderberry"]
"#;

    // Test last element
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.fruits[-1]"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "elderberry");

    // Test second to last
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.fruits[-2]"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "date");

    // Test first element using negative index
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.fruits[-5]"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "apple");

    // Test out of bounds negative index (should return error)
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "test.fruits[-10]"], toml_data);
    assert!(!success);
    assert!(stderr.contains("Array index -10 is out of bounds"));
}

#[test]
fn negative_array_set() {
    let toml_data = r#"
[test]
fruits = ["apple", "banana", "cherry"]
"#;

    // Set last element using negative index
    let (stdout, _stderr, success) = run_tomato_stdin(&["set", "test.fruits[-1]", "orange"], toml_data);
    assert!(success);
    assert!(stdout.contains("apple"));
    assert!(stdout.contains("banana"));
    assert!(stdout.contains("orange"));
    assert!(!stdout.contains("cherry"));

    // Set first element using negative index
    let (stdout, _stderr, success) = run_tomato_stdin(&["set", "test.fruits[-3]", "pear"], toml_data);
    assert!(success);
    assert!(stdout.contains("pear"));
    assert!(stdout.contains("banana"));
    assert!(stdout.contains("cherry"));
    assert!(!stdout.contains("apple"));
}

#[test]
fn negative_array_remove() {
    let toml_data = r#"
[test]
fruits = ["apple", "banana", "cherry", "date"]
"#;

    // Remove last element using negative index
    let (stdout, _stderr, success) = run_tomato_stdin(&["rm", "test.fruits[-1]"], toml_data);
    assert!(success);
    assert!(stdout.contains("apple"));
    assert!(stdout.contains("banana"));
    assert!(stdout.contains("cherry"));
    assert!(!stdout.contains("date"));
}

#[test]
fn single_quote_key_parsing() {
    let toml_data = r#"
[test]
"key with spaces" = "double quoted"
normalkey = "normal"
"key.with.dots" = "dotted"
"#;

    // Test single quotes for keys with spaces
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.'key with spaces'"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "double quoted");

    // Test mixed quoting
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "'test'.'key with spaces'"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "double quoted");

    // Test single quotes for keys with dots
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.'key.with.dots'"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "dotted");
}

#[test]
fn single_quote_edge_cases() {
    let toml_data = r#"
[test]
"" = "empty key"
"true" = "boolean string key"
"false" = "another boolean string key"
"#;

    // Test empty single-quoted key
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.''"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "empty key");

    // Test single-quoted boolean string keys
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.'true'"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "boolean string key");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "test.'false'"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "another boolean string key");
}

#[test]
fn single_quote_with_double_quotes_inside() {
    let toml_data = r#"
[test]
'key "with" quotes' = "value with embedded quotes"
"#;

    // Single quotes should handle double quotes inside without escaping
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", r#"test.'key "with" quotes'"#], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "value with embedded quotes");
}

#[test]
fn bare_keys_that_look_like_numbers() {
    let toml_data = r#"
2fa = "enabled"
007 = "bond"
7 = "not bond"

[versions]
1 = "one"
"#;

    let (stdout, stderr, success) = run_tomato_stdin(&["get", "2fa"], toml_data);
    assert!(success, "a bare key may start with a digit: {stderr}");
    assert_eq!(stdout.trim(), "enabled");

    // Leading zeros are part of the key; `007` and `7` are different keys.
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "007"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "bond");
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "7"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "not bond");

    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "versions.1"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "one");

    // Setting writes the key as given, not a renumbered one.
    let (stdout, _stderr, success) = run_tomato_stdin(&["set", "007", "moneypenny"], toml_data);
    assert!(success);
    assert!(stdout.contains("007 = \"moneypenny\""));
    assert!(stdout.contains("7 = \"not bond\""));
}

#[test]
fn append_types_values_the_way_set_does() {
    let toml_data = r#"
[test]
nums = [1, 2]
flags = [true]
names = ["one"]
"#;

    // An unquoted number stays a number, so the array stays homogeneous
    let (stdout, _stderr, success) = run_tomato_stdin(&["append", "test.nums", "42"], toml_data);
    assert!(success);
    assert!(stdout.contains("nums = [1, 2, 42]"));

    let (stdout, _stderr, success) = run_tomato_stdin(&["append", "test.flags", "false"], toml_data);
    assert!(success);
    assert!(stdout.contains("flags = [true, false]"));

    // Plain words are strings, and quoting forces a string, exactly as for `set`
    let (stdout, _stderr, success) = run_tomato_stdin(&["append", "test.names", "two"], toml_data);
    assert!(success);
    assert!(stdout.contains(r#"names = ["one", "two"]"#));

    let (stdout, _stderr, success) = run_tomato_stdin(&["append", "test.names", "'42'"], toml_data);
    assert!(success);
    assert!(stdout.contains(r#"names = ["one", "42"]"#));
}

#[test]
fn escapes_in_double_quoted_keys() {
    // The file spells its keys with TOML escapes: `aAb` by code point, and a key
    // containing a tab.
    let toml_data = "\"a\\u0041b\" = 1\n\"tab\\there\" = 2\n";

    // The same spelling on the command line names the same key...
    let (stdout, stderr, success) = run_tomato_stdin(&["get", "\"a\\u0041b\""], toml_data);
    assert!(success, "{stderr}");
    assert_eq!(stdout.trim(), "1");
    let (stdout, stderr, success) = run_tomato_stdin(&["get", "\"tab\\there\""], toml_data);
    assert!(success, "{stderr}");
    assert_eq!(stdout.trim(), "2");

    // ...and so does the plain one.
    let (stdout, _stderr, success) = run_tomato_stdin(&["get", "aAb"], toml_data);
    assert!(success);
    assert_eq!(stdout.trim(), "1");

    // An escape TOML does not define is a mistake, not a literal backslash.
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "\"a\\qb\""], toml_data);
    assert!(!success);
    assert!(stderr.contains("Unknown escape sequence"));
}

// Error handling integration tests
#[test]
fn array_bounds_error() {
    let toml_data = r#"
[test]
fruits = ["apple", "banana", "cherry"]
"#;

    // Test positive index out of bounds
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "test.fruits[5]"], toml_data);
    assert!(!success);
    assert!(stderr.contains("Array index 5 is out of bounds"));
    assert!(stderr.contains("The array has 3 elements"));
    assert!(stderr.contains("Valid indices are 0 to 2"));
    assert!(stderr.contains("tomato::array_bounds"));

    // Test negative index out of bounds
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "test.fruits[-10]"], toml_data);
    assert!(!success);
    assert!(stderr.contains("Array index -10 is out of bounds"));
    assert!(stderr.contains("from -1 to -3"));

    // The most negative index there is must be an ordinary bounds error, not a panic
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "test.fruits[-9223372036854775808]"], toml_data);
    assert!(!success);
    assert!(stderr.contains("Array index -9223372036854775808 is out of bounds"));
    assert!(!stderr.contains("panicked"));
}

#[test]
fn cannot_append_to_non_array_error() {
    let toml_data = r#"
[test]
name = "string value"
count = 42
flag = true
"#;

    // Test appending to string
    let (_stdout, stderr, success) = run_tomato_stdin(&["append", "test.name", "value"], toml_data);
    assert!(!success);
    assert!(stderr.contains("Cannot append to non-array at 'test.name'"));
    assert!(stderr.contains("is a string, not an array"));

    // Test appending to integer
    let (_stdout, stderr, success) = run_tomato_stdin(&["append", "test.count", "value"], toml_data);
    assert!(!success);
    assert!(stderr.contains("is an integer, not an array"));

    // Test appending to boolean
    let (_stdout, stderr, success) = run_tomato_stdin(&["append", "test.flag", "value"], toml_data);
    assert!(!success);
    assert!(stderr.contains("is a boolean, not an array"));
}

#[test]
fn invalid_key_syntax_errors() {
    let toml_data = r#"
[test]
key = "value"
"#;

    // Test unterminated quote
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", r#"test."unterminated"#], toml_data);
    assert!(!success);
    assert!(stderr.contains("Unterminated quoted string"));

    // Test invalid bracket syntax
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "test.key["], toml_data);
    assert!(!success);
    assert!(stderr.contains("Expected number in array index"));

    // Test empty key
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", ""], toml_data);
    assert!(!success);
    assert!(stderr.contains("Empty key specification"));
}

#[test]
fn unsupported_format_error() {
    // Test unsupported format
    let (_stdout, stderr, success) = run_tomato(&["get", "--format", "xml", "test.key", "fixtures/sample.toml"]);
    assert!(!success);
    assert!(
        stderr.contains("invalid value 'xml' for '--format <FORMAT>'"),
        "{stderr}"
    );
    assert!(stderr.contains("possible values: raw, bash, json, toml"), "{stderr}");

    // The name of a format is not case-sensitive.
    let (stdout, stderr, success) = run_tomato_stdin(&["--format", "JSON", "get", "a"], "a = \"x\"\n");
    assert!(success, "{stderr}");
    assert_eq!(stdout, "\"x\"\n");
}

// Keys command tests
#[test]
fn keys_command_table() {
    let (stdout, _stderr, success) = run_tomato(&["keys", "testcases", "fixtures/sample.toml"]);
    assert!(success);
    let lines: Vec<&str> = stdout.trim().split('\n').collect();
    assert!(lines.contains(&"are_complete"));
    assert!(lines.contains(&"are_passing"));
    assert!(lines.contains(&"fruits"));
    assert!(lines.contains(&"hashes"));
    assert!(lines.contains(&"inline_table"));
    assert!(lines.contains(&"numbers"));
    assert!(lines.contains(&"phrases"));
    assert!(lines.contains(&"when"));
}

#[test]
fn keys_command_inline_table() {
    let (stdout, _stderr, success) = run_tomato(&["keys", "testcases.inline_table", "fixtures/sample.toml"]);
    assert!(success);
    let lines: Vec<&str> = stdout.trim().split('\n').collect();
    assert!(lines.contains(&"catname"));
    assert!(lines.contains(&"class"));
    assert!(lines.contains(&"fruit"));
    assert!(lines.contains(&"safe_pet"));
}

#[test]
fn keys_command_json_format() {
    let (stdout, _stderr, success) = run_tomato(&[
        "keys",
        "--format",
        "json",
        "testcases.inline_table",
        "fixtures/sample.toml",
    ]);
    assert!(success);
    assert!(stdout.contains("["));
    assert!(stdout.contains("]"));
    assert!(stdout.contains("\"catname\""));
    assert!(stdout.contains("\"fruit\""));
}

#[test]
fn keys_command_bash_format() {
    let (stdout, _stderr, success) = run_tomato(&[
        "keys",
        "--format",
        "bash",
        "testcases.inline_table",
        "fixtures/sample.toml",
    ]);
    assert!(success);
    assert!(stdout.contains("( "));
    assert!(stdout.contains(" )"));
    assert!(stdout.contains("'catname'"));
    assert!(stdout.contains("'fruit'"));
}

#[test]
fn keys_command_error_on_non_table() {
    let (_stdout, stderr, success) = run_tomato(&["keys", "testcases.are_passing", "fixtures/sample.toml"]);
    assert!(!success);
    assert!(stderr.contains("Cannot list keys on boolean"));
    assert!(stderr.contains("tomato::not_a_table"));
}

#[test]
fn keys_command_error_on_missing_key() {
    let (_stdout, stderr, success) = run_tomato(&["keys", "nonexistent", "fixtures/sample.toml"]);
    assert!(!success);
    assert!(stderr.contains("Key 'nonexistent' not found"));
    assert!(stderr.contains("tomato::key_not_found"));
}

#[test]
fn keys_command_stdin() {
    let toml_data = r#"
[test]
key1 = "value1"
key2 = "value2"
key3 = "value3"
"#;

    let (stdout, _stderr, success) = run_tomato_stdin(&["keys", "test"], toml_data);
    assert!(success);
    let lines: Vec<&str> = stdout.trim().split('\n').collect();
    assert!(lines.contains(&"key1"));
    assert!(lines.contains(&"key2"));
    assert!(lines.contains(&"key3"));
}

/// Run tomato against `stdin_data` with nobody reading its output: the read end of
/// the stdout pipe is closed before tomato has anything to say.
fn run_tomato_with_closed_stdout(args: &[&str], stdin_data: &str) -> (String, std::process::ExitStatus) {
    let mut cmd = Command::new(TOMATO)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Failed to spawn tomato process");

    // tomato cannot write until it has read all of stdin, so closing the reader
    // first means every write it makes finds the pipe already closed.
    drop(cmd.stdout.take());
    feed(&mut cmd, stdin_data);

    let output = cmd.wait_with_output().expect("Failed to read output");
    (String::from_utf8_lossy(&output.stderr).to_string(), output.status)
}

#[test]
fn a_reader_that_goes_away_is_not_an_error() {
    let toml_data = "[package]\nname = \"demo\"\nkeywords = [\"a\", \"b\"]\n";

    for args in [
        vec!["get", "package.name"],
        vec!["keys", "package"],
        vec!["set", "package.name", "other"],
        vec!["--format", "json", "rm", "package.name"],
        vec!["append", "package.keywords", "c"],
    ] {
        let (stderr, status) = run_tomato_with_closed_stdout(&args, toml_data);
        assert!(status.success(), "{args:?} exited with {status}: {stderr}");
        assert_eq!(stderr, "", "{args:?} should have nothing to say");
    }

    let (stderr, status) = run_tomato_with_closed_stdout(&["completions", "bash"], "");
    assert!(status.success(), "completions exited with {status}: {stderr}");
}

#[test]
fn values_are_typed_by_toml_grammar() {
    for (typed, written) in [
        ("2024-01-01", "2024-01-01"),
        ("10:30:00", "10:30:00"),
        ("2024-01-01T10:00:00Z", "2024-01-01T10:00:00Z"),
        ("[]", "[]"),
        ("[1, 2]", "[1, 2]"),
        ("{ x = 1 }", "{ x = 1 }"),
        // In quotes, it is a string.
        ("\"[]\"", "\"[]\""),
        ("'2024-01-01'", "\"2024-01-01\""),
        // Not TOML for anything, so a string.
        ("1.2.3", "\"1.2.3\""),
        ("[skip ci]", "\"[skip ci]\""),
    ] {
        let (edited, stderr, success) = run_tomato_stdin(&["set", "k", typed], "a = 1\n");
        assert!(success, "{stderr}");
        assert_eq!(edited, format!("a = 1\nk = {written}\n"), "set k {typed}");

        let (edited, stderr, success) = run_tomato_stdin(&["append", "list", typed], "list = [0]\n");
        assert!(success, "{stderr}");
        assert_eq!(edited, format!("list = [0, {written}]\n"), "append list {typed}");
    }
}

#[test]
fn structures_can_be_built_a_piece_at_a_time() {
    let doc = "[tool.sources]\ntorchvision = 1\n";
    let (doc, stderr, success) = run_tomato_stdin(&["set", "tool.sources.torch", "[]"], doc);
    assert!(success, "{stderr}");
    let (doc, stderr, success) = run_tomato_stdin(&["append", "tool.sources.torch", "{}"], &doc);
    assert!(success, "{stderr}");
    let (doc, stderr, success) = run_tomato_stdin(&["set", "tool.sources.torch[0].index", "pytorch-cpu"], &doc);
    assert!(success, "{stderr}");
    let (doc, stderr, success) = run_tomato_stdin(
        &["append", "tool.sources.torch", "{ index = \"other\", marker = 'x' }"],
        &doc,
    );
    assert!(success, "{stderr}");
    assert_eq!(
        doc,
        "[tool.sources]\ntorchvision = 1\ntorch = [{ index = \"pytorch-cpu\" }, { index = \"other\", marker = 'x' }]\n"
    );
}

#[test]
fn what_get_prints_as_toml_can_be_set_again() {
    let doc = "d = 1979-05-27T07:32:00Z\nt = 07:32:00\narr = [1, [2, 3], \"a\\tb\"]\n\
               tbl = { a = 1, b = { c = [true] } }\nflag = false\nn = 3.10\nmulti = [\n  1, # one\n  2,\n]\n";
    for key in ["d", "t", "arr", "tbl", "flag", "n", "multi"] {
        let (value, stderr, success) = run_tomato_stdin(&["-f", "toml", "get", key], doc);
        assert!(success, "{stderr}");
        let value = value.trim_end_matches('\n');
        let (copied, stderr, success) = run_tomato_stdin(&["set", "copy", value], doc);
        assert!(success, "{stderr}");

        let (original, _, _) = run_tomato_stdin(&["-f", "json", "get", key], &copied);
        let (copy, stderr, success) = run_tomato_stdin(&["-f", "json", "get", "copy"], &copied);
        assert!(success, "{stderr}");
        assert_eq!(copy, original, "{key} came back as something else:\n{copied}");
    }
}

#[test]
fn negative_numbers_are_values_not_flags() {
    let toml_data = "n = 1\narr = [1]\n-1 = \"bare\"\n";

    let (stdout, stderr, success) = run_tomato_stdin(&["set", "n", "-5"], toml_data);
    assert!(success, "{stderr}");
    assert!(stdout.contains("n = -5\n"), "{stdout}");

    let (stdout, stderr, success) = run_tomato_stdin(&["set", "n", "-2.5"], toml_data);
    assert!(success, "{stderr}");
    assert!(stdout.contains("n = -2.5\n"), "{stdout}");

    let (stdout, stderr, success) = run_tomato_stdin(&["append", "arr", "-3"], toml_data);
    assert!(success, "{stderr}");
    assert!(stdout.contains("arr = [1, -3]\n"), "{stdout}");

    // `-1` is a valid bare key.
    let (stdout, stderr, success) = run_tomato_stdin(&["get", "-1"], toml_data);
    assert!(success, "{stderr}");
    assert_eq!(stdout, "bare\n");

    // A real flag after the key is still a flag.
    let (stdout, stderr, success) = run_tomato_stdin(&["set", "n", "-f", "json", "7"], toml_data);
    assert!(success, "{stderr}");
    assert!(stdout.contains(r#""n":7"#), "{stdout}");
}

#[test]
fn numbers_are_written_as_typed() {
    let toml_data = "k = \"old\"\nlist = [1.5]\n";

    // A number TOML can read goes in with its text untouched.
    for typed in ["3.10", "1e3", "1_000", "0xFF", "+7"] {
        let (stdout, stderr, success) = run_tomato_stdin(&["set", "k", typed], toml_data);
        assert!(success, "{stderr}");
        assert!(
            stdout.contains(&format!("k = {typed}\n")),
            "set k {typed} wrote: {stdout}"
        );
    }

    // Anything else is a string, and keeps every character.
    for typed in ["02134", "9223372036854775808", "1e400", ".5", "infinity"] {
        let (stdout, stderr, success) = run_tomato_stdin(&["set", "k", typed], toml_data);
        assert!(success, "{stderr}");
        assert!(
            stdout.contains(&format!("k = \"{typed}\"\n")),
            "set k {typed} wrote: {stdout}"
        );
    }

    let (stdout, stderr, success) = run_tomato_stdin(&["append", "list", "3.10"], toml_data);
    assert!(success, "{stderr}");
    assert!(stdout.contains("list = [1.5, 3.10]\n"), "{stdout}");
}

/// Run a mutating command on `toml_data` twice, once through a file and once
/// through stdin, and return the document each one produced.
fn edit_both_ways(args: &[&str], toml_data: &str) -> (String, String) {
    let dir = tempfile::tempdir().expect("Failed to create temp dir");
    let path = dir.path().join("config.toml");
    fs::write(&path, toml_data).expect("Failed to write test file");
    let mut file_args = args.to_vec();
    file_args.push(path.to_str().expect("temp path should be valid UTF-8"));
    let (_stdout, stderr, success) = run_tomato(&file_args);
    assert!(success, "{stderr}");
    let in_file = fs::read_to_string(&path).expect("Failed to read test file");

    let (stdout, stderr, success) = run_tomato_stdin(args, toml_data);
    assert!(success, "{stderr}");
    (in_file, stdout)
}

#[test]
fn an_edit_keeps_the_line_endings_it_found() {
    let crlf = "# settings\r\n[package]\r\nname = \"demo\"\r\nlist = [\r\n    1,\r\n]\r\n";

    let (in_file, on_stdout) = edit_both_ways(&["set", "package.name", "other"], crlf);
    let expected = crlf.replace("demo", "other");
    assert_eq!(in_file, expected);
    assert_eq!(on_stdout, expected);

    // Lines the edit adds get the same ending as the rest.
    let (in_file, on_stdout) = edit_both_ways(&["append", "package.list", "2"], crlf);
    let expected = crlf.replace("    1,\r\n", "    1,\r\n    2,\r\n");
    assert_eq!(in_file, expected);
    assert_eq!(on_stdout, expected);

    // A newline inside a string is part of its value, and is not a line ending.
    let with_string = "a = 1\r\nb = 2\r\ns = \"\"\"one\ntwo\"\"\"\r\n";
    let (in_file, on_stdout) = edit_both_ways(&["set", "a", "5"], with_string);
    assert_eq!(in_file, with_string.replace("a = 1", "a = 5"));
    assert_eq!(on_stdout, with_string.replace("a = 1", "a = 5"));
    let (edited, stderr, success) = run_tomato_stdin(&["set", "k", "line1\nline2"], "a = 1\r\nb = 2\r\n");
    assert!(success, "{stderr}");
    let (value, stderr, success) = run_tomato_stdin(&["--format", "json", "get", "k"], &edited);
    assert!(success, "{stderr}");
    assert_eq!(value, "\"line1\\nline2\"\n");

    // And a file with unix line endings does not acquire any others.
    let lf = crlf.replace("\r\n", "\n");
    let (in_file, on_stdout) = edit_both_ways(&["set", "package.name", "other"], &lf);
    assert_eq!(in_file, lf.replace("demo", "other"));
    assert_eq!(on_stdout, lf.replace("demo", "other"));
}

#[test]
fn an_edit_keeps_a_byte_order_mark() {
    let with_mark = "\u{feff}name = \"demo\"\n";
    let (in_file, on_stdout) = edit_both_ways(&["set", "name", "other"], with_mark);
    assert_eq!(in_file, "\u{feff}name = \"other\"\n");
    assert_eq!(on_stdout, "\u{feff}name = \"other\"\n");
}

#[test]
fn an_edit_does_not_end_a_last_line_that_was_not_ended() {
    let (in_file, on_stdout) = edit_both_ways(&["set", "name", "other"], "name = \"demo\"");
    assert_eq!(in_file, "name = \"other\"");
    assert_eq!(on_stdout, "name = \"other\"");

    let (in_file, on_stdout) = edit_both_ways(&["set", "more", "1"], "name = \"demo\"");
    assert_eq!(in_file, "name = \"demo\"\nmore = 1");
    assert_eq!(on_stdout, "name = \"demo\"\nmore = 1");

    // A file with nothing in it has no last line to leave unended.
    let (in_file, on_stdout) = edit_both_ways(&["set", "name", "other"], "");
    assert_eq!(in_file, "name = \"other\"\n");
    assert_eq!(on_stdout, "name = \"other\"\n");
}

#[test]
fn stdin_output_is_the_document_and_nothing_more() {
    // Each pass used to add a blank line to the end.
    let mut doc = String::from("a = 1\n");
    for value in ["2", "3", "4"] {
        let (stdout, stderr, success) = run_tomato_stdin(&["set", "a", value], &doc);
        assert!(success, "{stderr}");
        doc = stdout;
    }
    assert_eq!(doc, "a = 4\n");

    // A command that changes nothing hands back exactly what it was given, even
    // text that toml_edit would not write that way itself.
    let odd = "\u{feff}a = 1\r\nb = 2\nc = 3";
    let (stdout, stderr, success) = run_tomato_stdin(&["rm", "missing"], odd);
    assert!(success, "{stderr}");
    assert_eq!(stdout, odd);
}

#[test]
fn bash_tables_evaluated_one_after_another_do_not_mix() {
    let toml_data = r#"
[database]
host = "db"
password = "hunter2"

[cache]
host = "cache"

[odd]
"" = "multi\nline"
ok = 2
"#;
    let (database, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "database"], toml_data);
    assert!(success);
    let (cache, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "cache"], toml_data);
    assert!(success);

    // Both tables arrive in `bashval`. The second must not show the first one's keys.
    let script = r#"set -e; eval "$1"; eval "$2"; printf '%s\n' "${bashval[host]}" "${bashval[password]-unset}" "${#bashval[@]}""#;
    let modern = Command::new("bash")
        .args(["-c", "(( BASH_VERSINFO[0] >= 4 ))"])
        .status()
        .is_ok_and(|status| status.success());
    if !modern {
        eprintln!("skipping: needs bash 4 or newer on the PATH");
        return;
    }
    let result = Command::new("bash")
        .args(["-c", script, "eval_two", database.trim(), cache.trim()])
        .output()
        .expect("Failed to run bash");
    assert!(result.status.success());
    assert_eq!(String::from_utf8_lossy(&result.stdout), "cache\nunset\n1\n");

    // An empty key is valid TOML and an invalid bash subscript. It is left out,
    // and bash has no complaint about the rest.
    let (odd, _stderr, success) = run_tomato_stdin(&["--format", "bash", "get", "odd"], toml_data);
    assert!(success);
    let script = r#"set -e; eval "$1"; printf '%s\n' "${bashval[ok]}" "${#bashval[@]}""#;
    let result = Command::new("bash")
        .args(["-c", script, "eval_odd", odd.trim()])
        .output()
        .expect("Failed to run bash");
    assert!(result.status.success());
    assert_eq!(String::from_utf8_lossy(&result.stdout), "2\n1\n");
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "",
        "bash complained about: {odd}"
    );
}

#[test]
fn an_edit_that_would_write_unreadable_toml_is_refused() {
    // A key this deep becomes inline tables nested past the parser's recursion
    // limit: toml_edit will render the document and then refuse to read it.
    let deep: Vec<String> = (0..100).map(|n| format!("k{n}")).collect();
    let deep = deep.join(".");

    let dir = tempfile::tempdir().expect("Failed to create temp dir");
    let path = dir.path().join("config.toml");
    fs::write(&path, "a = 1\n").expect("Failed to write test file");
    let path_str = path.to_str().expect("temp path should be valid UTF-8");

    let (_stdout, stderr, success) = run_tomato(&["--backup", "set", &deep, "1", path_str]);
    assert!(!success);
    assert!(stderr.contains("tomato::unreadable_result"), "{stderr}");
    assert_eq!(fs::read_to_string(&path).expect("Failed to read test file"), "a = 1\n");
    assert!(!dir.path().join("config.toml.bak").exists());

    // The same goes for a document on its way down a pipe.
    let (stdout, stderr, success) = run_tomato_stdin(&["set", &deep, "1"], "a = 1\n");
    assert!(!success);
    assert!(stderr.contains("tomato::unreadable_result"), "{stderr}");
    assert_eq!(stdout, "");

    // A key of ordinary depth is fine.
    let (stdout, stderr, success) = run_tomato_stdin(&["set", "a.b.c.d.e.f", "1"], "");
    assert!(success, "{stderr}");
    assert_eq!(stdout, "a = { b = { c = { d = { e = { f = 1 } } } } }\n");
}

#[test]
fn exists_tells_absent_from_broken() {
    let status_of = |args: &[&str], stdin_data: Option<&str>| {
        let mut cmd = Command::new(TOMATO)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("Failed to spawn tomato process");
        if let Some(data) = stdin_data {
            feed(&mut cmd, data);
        }
        let output = cmd.wait_with_output().expect("Failed to read output");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "",
            "exists prints nothing to stdout"
        );
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )
    };
    let doc = Some("a = 1\nlist = [1, 2]\n[t]\nk = true\n");

    // Yes.
    for key in ["a", "list[1]", "list[-1]", "t", "t.k"] {
        assert_eq!(
            status_of(&["exists", key], doc),
            (Some(0), String::new()),
            "exists {key}"
        );
    }
    // No, in every shape that takes, and quietly.
    for key in ["zz", "t.zz", "zz.deeper", "list[2]", "a.b", "a[0]", "t[0]"] {
        assert_eq!(
            status_of(&["exists", key], doc),
            (Some(1), String::new()),
            "exists {key}"
        );
    }
    // Cannot say.
    let (status, stderr) = status_of(&["exists", "a"], Some("not = = toml\n"));
    assert_eq!(status, Some(2), "{stderr}");
    assert!(stderr.contains("TOML parse error"), "{stderr}");
    let (status, stderr) = status_of(&["exists", "a["], doc);
    assert_eq!(status, Some(2), "{stderr}");
    assert!(stderr.contains("tomato::invalid_key"), "{stderr}");
    let (status, stderr) = status_of(&["exists", "a", "no/such/file.toml"], None);
    assert_eq!(status, Some(2), "{stderr}");
    assert!(stderr.contains("No such file"), "{stderr}");
}

#[test]
fn file_errors_name_the_file() {
    let (_stdout, stderr, success) = run_tomato(&["get", "a", "no/such/file.toml"]);
    assert!(!success);
    assert!(stderr.contains("Cannot read 'no/such/file.toml'"), "{stderr}");
    assert!(stderr.contains("No such file or directory"), "{stderr}");

    let (_stdout, stderr, success) = run_tomato(&["set", "a", "1", "no/such/file.toml"]);
    assert!(!success);
    assert!(stderr.contains("Cannot read 'no/such/file.toml'"), "{stderr}");
}

#[test]
fn error_messages_read_as_english() {
    let doc = "a = 1\nn = 5\n";

    // The token is shown as typed, not as the parser's own data structure.
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", r#"a."b"fa"#], doc);
    assert!(!success);
    assert!(stderr.contains("Unexpected 'fa'"), "{stderr}");
    assert!(!stderr.contains("Name("), "{stderr}");

    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "n[0]"], doc);
    assert!(!success);
    assert!(stderr.contains("refers to an integer"), "{stderr}");
}

#[test]
fn a_command_that_fails_before_reading_its_input_still_reports() {
    // More input than a pipe holds, so tomato has exited before it is all written.
    let doc = "a = 1\n".repeat(50_000);
    let (_stdout, stderr, success) = run_tomato_stdin(&["get", "a..b"], &doc);
    assert!(!success);
    assert!(stderr.contains("tomato::invalid_key"), "{stderr}");
}

#[test]
fn the_readme_shows_the_real_help_text() {
    let (help, _stderr, success) = run_tomato(&["--help"]);
    assert!(success);

    // The example the help text gives has to work as written.
    assert!(help.contains("`tomato get package.name Cargo.toml`"), "{help}");
    let (name, stderr, success) = run_tomato(&["get", "package.name", "Cargo.toml"]);
    assert!(success, "{stderr}");
    assert_eq!(name, "tomato-toml\n");

    // The README pastes the help text. Keep the copy honest: after a change to
    // the help, paste the new output of `tomato --help` into the README.
    let readme = fs::read_to_string("README.md").expect("Failed to read README.md");
    let pasted = readme
        .split("```text\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("README.md should have a ```text block holding the help text");
    let without_trailing_spaces = |text: &str| text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
    assert_eq!(without_trailing_spaces(pasted), without_trailing_spaces(&help));
}
