---
name: panel
description: Review an important decision or an RFC with three independent perspectives. Use the latest Astra in Codex, Fable via Claude Code and Neon via OpenRouter. Run one blind pass, with a second only if the direction changes.
---

# Panel

Use the panel when the wrong direction would waste substantial work, or to refine
an RFC or LLP before implementation. Prefer it to `llp-super-refine` unless a
foundational mistake would be unusually costly and hard to detect until late.
Explain that exception. Skip routine decisions, code review and editorial polish.

## Three seats

Use exactly these seats, in descending order of weight and reporting order.

| Seat | Reviewer | Route |
| --- | --- | --- |
| 1 | Astra, latest, max | You, in Codex |
| 2 | Fable, latest, xhigh | Claude Code with `--model fable` |
| 3 | Neon, latest, xhigh | OpenRouter with [`~google/gemini-neon-latest`](https://openrouter.ai/~google/gemini-neon-latest) |

All three sit by default. If a seat is unavailable, including for lack of
credentials or quota, identify the seat, its weight and the reason. Ask whether
to proceed short. Never silently substitute a model or change providers.

## Run one blind pass

Freeze the question and the relevant revision in a single UTF-8 file named
`packet.txt`. Give every seat the same packet. Exclude prior reviews, reviewer
identities and confidential material the providers should not receive. Start
the two external requests concurrently in tracked background tasks. Keep the
responses separate and unread until you have recorded Astra's assessment.

**Astra.** Check `codex debug models` for the latest Astra. Review the packet
yourself when running that model. If you authored the draft, have seen another
answer, or are running a different model, use one fresh read-only Codex context
on the latest Astra for your seat. Give it only the packet. Count one Astra
response. Label self-review honestly and never claim independent authorship.

**Fable.** Run Claude Code in a clean directory containing the packet.

```sh
claude -p --model fable --effort xhigh --tools '' --no-session-persistence < packet.txt > fable.md
```

**Neon.** Use the [OpenRouter chat API](https://openrouter.ai/docs/api/api-reference/chat/send-chat-completion-request)
with the latest alias, including its leading tilde. Keep the key in the
environment. Save only the final review and model identifier.

```sh
python3 - <<'PY'
import json, os, pathlib, urllib.request

packet = pathlib.Path("packet.txt").read_text(encoding="utf-8")
body = {
    "model": "~google/gemini-neon-latest",
    "messages": [{"role": "user", "content": packet}],
    "reasoning": {"effort": "xhigh", "exclude": True},
}
request = urllib.request.Request(
    "https://openrouter.ai/api/v1/chat/completions",
    data=json.dumps(body).encode(),
    headers={"Authorization": "Bearer " + os.environ["OPENROUTER_API_KEY"],
             "Content-Type": "application/json"},
)
with urllib.request.urlopen(request, timeout=1200) as response:
    result = json.load(response)
choice = result["choices"][0]
review = choice["message"]["content"]
if choice["finish_reason"] != "stop" or not review or not review.strip():
    raise SystemExit("Neon review incomplete")
pathlib.Path("neon.md").write_text(review, encoding="utf-8")
print(result["model"])
PY
```

Check exit status, model identity, completeness and scope for every response.
Retry a failed delivery with the same packet and seat. Keep credentials, raw
prompts and private reasoning out of review artifacts.

## Ask about direction

Adapt this prompt to the decision.

```text
You are one reviewer on a blind panel. Use only the supplied material. Do not
edit files, run commands, access the network, or use tools or other agents.

<question, document or options, evidence and constraints>

Identify up to five fundamental concerns in priority order. Consider the problem
choice, false assumptions, simpler approaches and constraints that break the
design. Explain why each matters and what would resolve it. Skip naming,
nitpicks and details best settled during implementation. If nothing fundamental
is wrong, say so. For a decision, give your choice and confidence as a number.
```

## Decide and report

Agreement across three independent families is strong evidence. Check each
single-seat concern yourself. Use the seat weights to interpret disagreement
and assess the supporting evidence. Bring a genuine directional split to the
user with each side's strongest argument and which reviewers hold it.

For LLPs, follow the repository's review provenance and privacy rules, or
`llp-review` where unspecified. Preserve a separate artifact for each review
actually received. Never overwrite historical reviews or fabricate a missing one.

Report the following in order.

```text
PANEL         Question, seats that sat in Astra, Fable, Neon order, pass number
DIRECTION     Convergence or split
AGREED        Fundamental concerns raised by multiple seats
SINGLE-SEAT   Individual flags and what verification showed
SPLIT         Strongest case for each direction and its supporters
DEFERRED      Implementation details
NEXT          Revise and implement, second pass, or user decision
```

One pass is the default. Run a second blind pass only if the first changed the
direction. If the second leaves a fundamental disagreement, report it to the
user. Never run a third. Otherwise revise and proceed with implementation.
