pub const COMPACTION_MARKER: &str = "[COMPACTION]";

/// Which conversation is being summarized. The sections and safety wording
/// are shared; only the subject and continuation phrase differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstructionFlavor {
    Root,
    Child,
}

/// Summary request instruction. Root manual compaction may add a user focus;
/// the child path is automatic and has no manual focus.
pub(crate) fn compaction_instruction(
    flavor: InstructionFlavor,
    instruction: Option<&str>,
) -> String {
    let (subject, continuation) = match flavor {
        InstructionFlavor::Root => ("coding-assistant", "continue working"),
        InstructionFlavor::Child => ("subagent", "continue this task"),
    };
    let custom = instruction
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| {
            format!("\nThe user added a special request for this summary — emphasize it: {text}\n")
        })
        .unwrap_or_default();
    format!(
        "{COMPACTION_MARKER} Compress the {subject} conversation history above into a handoff summary for the same assistant to {continuation} with after compaction. Write it in the language the conversation has been using, with the following sections (skip sections that have no content):
1. User goals: what the user wants, including explicitly stated requirements, constraints, and preferences.
2. Completed: work that is done and verified conclusions (with exact file paths/symbols).
3. Key decisions: technical choices and their rationale; directions the user rejected or corrected.
4. In progress and pending: unfinished steps, concrete next-step plan, and known blockers. If an implementation plan has been approved or is being drafted, preserve its steps and settled decisions in full (execution continues from it after compaction).
5. Unverified and unknowns: files, schemas, or code paths not yet inspected, plus any earlier test/build/check results that were invalidated by subsequent edits (so post-compaction work does not treat stale green checks as current).
6. Important context: verbatim key error messages, commands, and non-obvious environment facts.
The harness automatically preserves the list of changed files and active background jobs separately — do not waste space transcribing them; focus on why decisions were made, hard facts, and exact next steps. Never invent details. Keep non-plan sections concise and information-dense (typically 400-800 words; longer only when needed to preserve an approved plan or verbatim errors in full).{custom}
Do not call any tools; output the summary text directly.
"
    )
}
