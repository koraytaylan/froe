# Question log: WPn — <scope>

This is the question log for one work package ([`process.md`](../process.md)
§2.3). Copy it to `questions/<wp>.md`, for example `questions/wp2.md`.

- **Implementer:** asks about behaviour only, never about how the JDK
  implements it.
- **Dirty-room analyst:** answers with observable behaviour, ideally as a
  probe the implementer can run through `run-probe.sh`. Answers never
  contain code, JDK-internal names, or internal structure.
- **Probe contradicts the spec:** the probe wins. Record the contradiction
  here as a correction, and the analyst amends the spec.

The log is kept as evidence. Never rewrite or delete an entry; add a
follow-up instead.

## Q1 — <short title>

- **Asked:** <date>, <implementer session>
- **Spec reference:** spec-....md §...
- **Question:** <the behaviour needed and why the spec does not settle it>
- **Answer:** <date>, <analyst session>
  <observable behaviour; a probe file path and its vector file if one was
  written>
- **Spec amended:** <yes, with a commit or section reference / no>

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
