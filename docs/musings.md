musings is a file for things i dislike about how i built the system

1. gumpla-pad needs to accept some type of cli input for values. SEC data is largely the same, but works by quarter. instead of making a yaml each quarter allow for templated yaml where gumpla pad can insert values
2.
'

The core insight is this: **the public data ecosystem is broken in a specific, exploitable way.** SEC, FEC, and similar datasets are authoritative by legal definition but not by quality. The SEC's job is disclosure, not validation. The FEC's job is transparency, not accuracy. Nobody is building the layer between "filed" and "trustworthy" at scale, and that gap is where Gumpla lives.

What you're building isn't an OSINT platform that ingests public data. It's a **data confidence infrastructure** that does three things nobody else does well together:

First, it models the full context of a fact — not just value and date, but dimensional qualifiers (`segments`, `qtrs`, `coreg`, `uom`) that determine whether a fact is what it appears to be. Most pipelines flatten this context out. Gumpla preserves it, which is what makes the $419B Invizyne row excludable by query rather than by manual inspection.

Second, it cross-references across sources. A fact that exists in SEC data means something different when it's corroborated by FEC donor records, legislative votes, and BLM land filings than when it stands alone. Corroboration is confidence. Contradiction is a flag. Neither signal exists in any single dataset.

Third, it scores and surfaces rather than dumps. The output isn't raw data — it's ranked, confidence-weighted findings that a journalist, compliance officer, or analyst can actually act on without being a data engineer first.

**Why this is lucrative long-term:** the customers for this aren't individual researchers, they're institutions that currently pay enormous amounts for data services that are still fundamentally just cleaned dumps — Bloomberg terminals, Refinitiv, various compliance data vendors. None of them are doing confidence scoring at the fact level across heterogeneous public sources. They're selling access. You're selling trustworthiness, which is a harder problem and a defensible moat once it's built.

The investigative journalism angle proves the architecture. The managed service monetizes it. And the confidence scoring layer is the thing that makes the managed service worth paying for rather than just running your own ClickHouse instance against public downloads.

Worth writing this down somewhere more permanent than a chat window.


So the real product insight is: Gumpla doesn't clean data, it contextualizes it. The confidence score isn't "this fact is correct," it's "this fact is well-supported by context." High confidence means multiple sources agree, the value is statistically plausible, dimensional qualifiers are clean, and the entity is well-resolved across the graph. Low confidence means one or more of those is missing — and that's not a reason to exclude the fact, it's a reason to investigate further.
That's actually a better story for the managed service too. You're not selling clean data — you're selling contextual intelligence on inherently messy public data. The messiness is a feature of the problem domain, not a bug in your platform.


"Replace gomitm with Pingora-based gumitm. Proxy owns step orchestration and delegates to deno workers. Eliminates golang dependency."