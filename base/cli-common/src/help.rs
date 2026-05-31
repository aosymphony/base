//! Help-text helpers: example blocks and kubectl-style help template.

/// Build a standardised "Examples:" block for clap's `after_help`.
///
/// Each entry is `(description, command)`. The block is rendered as:
///
/// ```text
/// Examples:
///   # Description one
///   $ command one
///
///   # Description two
///   $ command two
/// ```
///
/// Pass the result as the `after_help` argument on a clap subcommand.
pub fn example_block(entries: &[(&str, &str)]) -> String {
    let mut out = String::from("Examples:\n");
    for (i, (desc, cmd)) in entries.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str("  # ");
        out.push_str(desc);
        out.push('\n');
        out.push_str("  $ ");
        out.push_str(cmd);
        out.push('\n');
    }
    out
}

/// Macro form of [`example_block`] for use directly in clap attrs:
///
/// ```ignore
/// #[command(after_help = examples!{
///     "List all assets" => "asset asset list",
///     "Filter by category" => "asset asset list --category compute",
/// })]
/// ```
#[macro_export]
macro_rules! examples {
    ($($desc:expr => $cmd:expr),* $(,)?) => {
        $crate::example_block(&[$(($desc, $cmd)),*])
    };
}

/// A clap help template that mimics kubectl's layout: short description
/// at the top, usage line, then sections for commands, args, and options.
///
/// Apply via `#[command(help_template = cli_common::KUBECTL_HELP_TEMPLATE)]`
/// at the top-level `Cli` struct or any subcommand.
pub const KUBECTL_HELP_TEMPLATE: &str = "\
{about-with-newline}
{usage-heading} {usage}

{all-args}{after-help}\
";
