use std::{
    fs,
    path::{Path, PathBuf},
};

use refract_codec::sse::SseParser;

fn golden_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("golden")
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn looks_like_unredacted_secret(content: &str) -> Option<&'static str> {
    let bytes = content.as_bytes();
    for (idx, _) in content.match_indices("sk-") {
        let rest = &bytes[idx + 3..];
        let token_len = rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-' || **b == b'_')
            .count();
        let token = &content[idx..idx + 3 + token_len];
        if token_len >= 20 && !token.contains("redacted") && !token.contains("example") {
            return Some("sk-* API key pattern");
        }
    }
    for (idx, _) in content.match_indices("AIza") {
        let rest = &bytes[idx + 4..];
        let token_len = rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-' || **b == b'_')
            .count();
        if token_len >= 30 {
            return Some("AIza* Gemini API key pattern");
        }
    }
    for (idx, _) in content.match_indices("eyJ") {
        let tail = &content[idx..];
        let jwt_len = tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.')
            .count();
        let candidate = &tail[..jwt_len];
        if candidate.matches('.').count() == 2 && candidate.len() >= 40 {
            return Some("JWT bearer token pattern");
        }
    }
    None
}

#[test]
fn test_golden_fixtures_are_sanitized() {
    let root = golden_root();
    let mut files = Vec::new();
    collect_files(&root.join("fixtures"), &mut files);
    collect_files(&root.join("replay"), &mut files);

    assert!(
        !files.is_empty(),
        "expected golden directories under {}",
        root.display()
    );

    for file in files {
        if file.file_name().and_then(|n| n.to_str()) == Some(".gitkeep") {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", file.display()));
        if let Some(kind) = looks_like_unredacted_secret(&text) {
            panic!(
                "unredacted secret ({kind}) detected in golden fixture {}",
                file.display()
            );
        }
    }
}

#[test]
fn test_sse_raw_chunk_invariance() {
    let root = golden_root();
    let mut files = Vec::new();
    collect_files(&root.join("fixtures"), &mut files);
    collect_files(&root.join("replay"), &mut files);

    let sse_files: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".sse.raw"))
        })
        .collect();

    assert!(
        !sse_files.is_empty(),
        "expected at least one *.sse.raw fixture"
    );

    for path in sse_files {
        let raw = fs::read(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));

        let mut whole = SseParser::new();
        let mut expected = whole.feed(&raw);
        expected.extend(whole.finish());

        for chunk_size in [1usize, 3, 7] {
            let mut chunked = SseParser::new();
            let mut actual = Vec::new();
            for slice in raw.chunks(chunk_size) {
                actual.extend(chunked.feed(slice));
            }
            actual.extend(chunked.finish());
            assert_eq!(
                expected,
                actual,
                "SSE chunk invariance failed for {} at chunk_size={chunk_size}",
                path.display()
            );
        }
    }
}
