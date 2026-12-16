//! Select actionable lines from a failed Flutter or task transcript.

const TAIL_LINES: usize = 3;
const MAX_LINE_CHARS: usize = 300;

pub fn summarize(output: &str, outcome: &str) -> String {
    let mut ranked = None;
    let mut tail = std::collections::VecDeque::with_capacity(TAIL_LINES);
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let rank = priority(line);
        if rank > 0 && ranked.is_none_or(|(previous, _)| rank >= previous) {
            ranked = Some((rank, line));
        }
        if !boilerplate(line) {
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
    }
    if let Some((_, line)) = ranked {
        return bounded_line(line);
    }
    if tail.is_empty() {
        return bounded_line(outcome);
    }
    tail.into_iter()
        .map(bounded_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn priority(line: &str) -> u8 {
    let text = line.to_ascii_lowercase();
    if text.starts_with("error: prelaunchtask ")
        || text.starts_with("error: could not start prelaunchtask ")
    {
        return 4;
    }
    if boilerplate(&text) {
        return 0;
    }
    if text.contains(": error:") || text.starts_with("error:") || text.starts_with("fatal error:") {
        return 3;
    }
    if text.starts_with("unhandled exception")
        || text.starts_with("exception:")
        || text.starts_with("fatal:")
        || text.starts_with("[error]")
    {
        return 2;
    }
    if text.starts_with("failed to ") || text.starts_with("could not ") {
        return 1;
    }
    0
}

fn boilerplate(line: &str) -> bool {
    let text = line.to_ascii_lowercase();
    text.contains("failed with exit code")
        || text.starts_with("build failed")
        || text.starts_with("failure: build failed")
        || text.starts_with("exception: build process failed")
        || text.starts_with("error launching application on ")
        || text.starts_with("error: compilation failed")
        || text.starts_with("target kernel_snapshot")
        || text.starts_with("running gradle task ")
        || text.starts_with("running xcode build")
        || text.starts_with("* try:")
        || text.starts_with("> run with ")
        || text.starts_with("> get more help")
}

fn bounded_line(line: &str) -> String {
    let mut chars = line.chars().filter(|ch| !ch.is_control());
    let mut result: String = chars.by_ref().take(MAX_LINE_CHARS).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_diagnostic_ahead_of_build_wrappers_and_bounds_fallback() {
        assert_eq!(
            summarize(
                "Running Gradle task assembleDebug...\nlib/demo.dart:5:2: Error: Undefined name.\nError: Compilation failed.\nError: Gradle task failed with exit code 1\n",
                "exit 1"
            ),
            "lib/demo.dart:5:2: Error: Undefined name."
        );
        assert_eq!(
            summarize(
                "   \nignored\nbundle incomplete\nmissing executable\nsee output\nBUILD FAILED",
                "exit 1"
            ),
            "bundle incomplete\nmissing executable\nsee output"
        );
        assert_eq!(summarize("\nBUILD FAILED", "exit 1"), "exit 1");
        assert!(summarize(&"🧪".repeat(400), "exit 1").ends_with('…'));
    }
}
