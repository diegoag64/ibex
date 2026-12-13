---
name: panel
description: Get independent reviews from Astra, Fable and Neon on a hard directional decision or an RFC/LLP. Use when the user says "take it to the panel" or "ask the panel", or when a fork in direction is too consequential to decide alone. Opus is a substitute only.
---

# panel

Ask three reviewers the same question about the direction of a proposal. Run them in
parallel as tracked tasks, each with the same revision and no access to the others'
answers. Include the relevant text and context in the prompt so every reviewer sees it.

## Who sits on it

Use **Astra > Fable > Neon** in descending order of weight. Resolve the latest models
on each pass. In the commands below, `$prompt_file` holds the shared prompt.

**1. Astra via Codex.** Select the highest numeric Astra version listed by Codex.
If the catalog naming changes, inspect `codex debug models` for the latest Astra.
Never let an empty selection fall through to the default model.

```bash
astra=$(codex debug models | jq -er '
  [.models[] | select(.visibility == "list").slug
   | select(test("^gpt-[0-9]+([.][0-9]+)*-astra$"))]
  | max_by(split("-")[1] | split(".") | map(tonumber)) // empty') &&
codex exec -s read-only -m "$astra" -c 'model_reasoning_effort="max"' - < "$prompt_file"
```

**2. Fable via Claude Code CLI.** The `fable` alias selects the latest Fable.

```bash
claude -p --model fable --effort xhigh --tools "" < "$prompt_file"
```

**3. Neon via OpenRouter.** Use the [Gemini Neon Latest alias](https://openrouter.ai/~google/gemini-neon-latest)
through [Chat Completions](https://openrouter.ai/docs/quickstart). This example uses
curl 8.3+ and reads `OPENROUTER_API_KEY` from the environment.

```bash
set -o pipefail
jq -Rs '{model:"~google/gemini-neon-latest", reasoning:{effort:"xhigh"},
         messages:[{role:"user", content:.}]}' < "$prompt_file" |
  curl -fsS https://openrouter.ai/api/v1/chat/completions \
    --variable '%OPENROUTER_API_KEY' --expand-header 'Authorization: Bearer {{OPENROUTER_API_KEY}}' \
    -H 'Content-Type: application/json' --data-binary @- |
  jq -er '.choices[0] | select(.finish_reason == "stop").message.content | strings | select(length > 0)'
```

**Substitution.** If a primary is unavailable or out of quota, run Opus via Claude
Code CLI once in that seat using the same prompt. Record which reviewer it replaced
and why. Opus inherits the seat's weight. Never add a fourth review or count Opus
twice. If a seat still cannot be filled, report the gap and ask whether to proceed short.

```bash
claude -p --model opus --effort xhigh --tools "" < "$prompt_file"
```

## When to go

- **A hard decision about direction.** Two architectures, a build-vs-buy, whether to change
  course mid-program. The kind of fork where being wrong wastes the work built on top of it.
- **Refining an RFC or LLP.** One pass before implementation starts.

Skip the panel for code review or decisions you can make with over ~80% confidence.

**The panel replaces `llp-super-refine` in almost every case.** Super-refine iterates until
two families agree a document is ready, which spends rounds polishing details that are
cheaper to settle in code. Reserve it for planning a genuinely complex system where a
foundational error would be ruinous and impossible to see until late — and say why when
you reach for it.

## What to ask

**Foundational, directional, structural issues only.** Is this the right problem? The right
approach? Is there a load-bearing assumption that is wrong, a simpler shape that does the
same job, a constraint that kills it? Those are what the panel is for.

Nitpicks are explicitly out of scope. Naming, edge cases, API details, missing error paths —
they get worked out during implementation, where they are concrete and easier to judge.
Resolving them in prose first is effort spent twice.

Use the same prompt for every seat.

```
You are one reviewer on a panel. Do not spawn agents, clone anything, run remote
commands, or edit files. Read only.

<the document, or the decision with its context and the options>

Report up to five fundamental issues, most serious first. Look for a mistaken
goal, a flawed approach, a critical assumption that fails, a materially simpler
design or a constraint that breaks the proposal. Explain why each issue matters
and what you would do instead.

Do not report nitpicks, naming, edge cases, or details that implementation will
surface. If you have no fundamental concerns, say so — that is a useful answer.
For a decision, state which option you would choose and your confidence as a
number.
```

## Passes

**One pass by default.** Run a second only when the first changed the direction.
After two passes, bring any remaining disagreement to the user.

## Reading the results

- **Agreement across families is signal.** Give more weight to independent families
  raising the same issue. When Fable and Opus both sit, they represent one family.
- **Weight informs how to read splits and lone flags.** Give higher-ranked seats more
  weight when reviewers diverge or when deciding which concerns matter most.
- **A concern only one seat raises is a hypothesis.** Check it yourself before acting on it,
  starting with higher-weight seats.
- **Report splits on direction** with each side's strongest argument and which seats hold it.
- Save lower-priority details for implementation.

For an LLP, record each review actually received — one provenance-tracked artifact per seat,
never fabricated, never summarized into one — following the repository's own review-artifact
and privacy rules where it declares them (otherwise as `llp-review` does).

## Report

Report in seat order (Astra, Fable, Neon). Label any substitution in place.

```
PANEL: <question or document>        <seats that sat> · pass <N>

DIRECTION     <what the panel converged on, or "split">
AGREED        <fundamental issues raised by two or more seats>
SINGLE-SEAT   <issues one seat raised — checked: held up / did not>
SPLIT         <where seats disagreed on direction, each side's best argument>
DEFERRED      <below-the-bar items, left for implementation>
NEXT          <revise and implement / second pass / needs you>
```
