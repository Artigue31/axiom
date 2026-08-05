# Where Axiom stands next to Erlang/OTP, Akka, ROS, and Lustre/SCADE

Same rule as the other documents in this repo: every claim about Axiom here
is something already shipped and verified elsewhere in this repository
(linked, not restated on faith), and every claim about another project is
backed by a real source — official docs, an official blog post, a named
practitioner's well-known writing, or a peer-reviewed paper. Nothing here is
copied positioning; each comparison is a specific, checkable claim, and each
section ends with what Axiom still lacks next to that project, stated as
plainly as the strengths. This isn't an attempt to declare Axiom "better" —
it's four narrow, honest comparisons, plus one deliberate non-comparison.

## Erlang/OTP

**What Erlang/OTP does that Axiom's design closes off:**

- **Dialyzer, Erlang's static analyzer, is explicitly not sound.** It's
  built on "success typing," designed to never produce a false positive —
  which means, by the tool's own design, it *can and does* miss real type
  errors rather than risk flagging correct code
  ([erlang.org/doc/apps/dialyzer](https://www.erlang.org/doc/apps/dialyzer/dialyzer.html);
  the underlying algorithm, Lindahl & Sagonas 2006, discussed as inherently
  non-exhaustive in the OTP team's own 15-years-later retrospective,
  [ACM SIGPLAN Erlang Workshop 2021](https://dl.acm.org/doi/10.1145/3471871.3480952)).
  Axiom's `axiom check` catches a specific, narrower thing exhaustively
  instead: two strata declaring the same channel with different types, or
  different mailbox policies, is a hard compile-time error, not a
  best-effort warning (`type_checker.rs::check_channel_consistency` — see
  [SPEC.md](SPEC.md#channel-semantics)).
- **Process mailboxes have no bound or backpressure by default.** Erlang
  practitioner Fred Hébert (author of *Erlang in Anger*) documents this
  directly: an unbounded mailbox is "bound by memory limitations of the
  computer, and all control is lost" under sustained overload
  ([ferd.ca/handling-overload](https://ferd.ca/handling-overload.html)); OTP
  19 added an opt-in `max_heap_size` per-process guard, confirming there was
  none before and that it still isn't the default. Every Axiom channel
  declares its overflow policy in source — `fifo`, `keep_latest`, or
  `drop_oldest` — checked for cross-stratum agreement at compile time (same
  `check_channel_consistency` path; declared per SPEC.md).

**What Axiom doesn't have that Erlang/OTP does:** roughly three decades of
production hardening in real distributed, fault-tolerant systems at scale,
a mature supervision-tree ecosystem, hot code reloading (Erlang's own has a
real, documented limit — a third loaded module version kills processes
still running the first —
[erlang.org/doc/system/code_loading](https://www.erlang.org/doc/system/code_loading.html)
— but it exists at all, which Axiom's model doesn't attempt), and a battle-
tested BEAM VM instead of a young interpreter.

## Akka

**What Akka's business model creates that Axiom's doesn't:**

- **Akka stopped being Apache-2.0 licensed.** Lightbend moved all Akka
  modules to the Business Source License v1.1 starting with the version
  after 2.6.20, announced September 7, 2022
  ([akka.io/blog/lightbend-changes-its-software-licensing-model-for-akka-technology](https://akka.io/blog/lightbend-changes-its-software-licensing-model-for-akka-technology)).
  Organizations above $25M annual revenue require a paid subscription; each
  BSL release converts back to Apache-2.0 only three years later
  ([akka.io/bsl-license-faq](https://akka.io/bsl-license-faq)). The
  reaction was the community forking the last Apache-licensed release into
  **Apache Pekko**, which reached Apache Software Foundation top-level
  project status on May 16, 2024
  ([news.apache.org](https://news.apache.org/foundation/entry/apache-software-foundation-announces-new-top-level-project-apache-pekko)) —
  meaning a real fraction of the Akka ecosystem's engineering effort has
  gone into re-establishing a license Axiom has simply had since day one
  (`MIT OR Apache-2.0`, unconditionally). This isn't just Axiom's own
  license file: [PROVENANCE.md](PROVENANCE.md) audits the *entire*
  dependency tree, across every feature combination, and finds zero
  copyleft and zero missing license metadata — checked by a generated SBOM,
  not asserted.
- **Production observability is a paid tier.** Akka Insights (formerly
  Cinnamon) is documented as requiring "a subscription from Akka" for
  production use, with only a local developer sandbox free
  ([doc.akka.io/libraries/akka-insights](https://doc.akka.io/libraries/akka-insights/current/home.html)).
  Axiom's introspection builtins (`channel_depth()`, `active_spawns()`,
  `last_cycle_ms()`, `restart_count()`, `failure_count()`, and more — see
  `runtime.rs`'s `RuntimeMetrics`) are in the same binary everyone already
  has, with no paid tier at all — a narrower feature set, but the entire
  feature set, for free, permanently.

**What Axiom doesn't have that Akka does:** a mature typed-actor model with
years of real distributed-systems production use, cluster sharding, a
persistence/event-sourcing ecosystem, and — again — a battle-tested runtime
instead of a young one.

## ROS (Robot Operating System)

**What ROS's design leaves unchecked that Axiom's design closes:**

- **Whether a publisher and subscriber actually agree on a message type is
  a runtime discovery, not a build-time one.** ROS's TCPROS connection
  header exchanges type information at the moment a subscriber opens the
  socket — mismatches surface as a runtime connection warning, not a
  pre-flight error (community-documented example:
  [answers.ros.org/question/360278](https://answers.ros.org/question/360278/ros-warn-could-not-process-inbound-connection-topic-types-do-not-match/),
  *"ROS WARN Could not process inbound connection: topic types do not
  match"*). `axiom check` verifies every channel's type (and mailbox
  policy) agreement across the *entire* program graph before anything runs,
  the same mechanism cited above for Erlang.
- **ROS 2's default DDS discovery has real, acknowledged overhead at
  scale.** Eclipse Zenoh's engineering write-up states plainly that
  "the amount of discovery traffic generated by real-world applications
  grows quadratically in the number of nodes," and that it "becomes
  extremely severe... over wireless technologies"
  ([zenoh.io/blog/2021-03-23-discovery](https://zenoh.io/blog/2021-03-23-discovery/)) —
  serious enough that ROS 2's own docs ship a tutorial specifically to
  mitigate it
  ([docs.ros.org — Improved Dynamic Discovery](https://docs.ros.org/en/rolling/Tutorials/Advanced/Improved-Dynamic-Discovery.html)).
  Axiom's channels are declared endpoints in source, not dynamically
  discovered at runtime — which sidesteps this specific problem class
  structurally, at the honest cost of the dynamic-node convenience ROS
  offers instead (see below).

**Where Axiom does *not* have a clean advantage, stated plainly because it
would be dishonest not to:** ROS 1's original design transmits everything
in clear text with no access control by design — its own creators wrote the
SROS security paper describing this gap directly
([arxiv.org/abs/1611.07060](https://arxiv.org/abs/1611.07060), *"all
network traffic is transmitted in clear text"*) — and ROS 2 later closed
much of it with DDS-Security. Axiom's own `tcp://` channels used to be
identically unauthenticated, unencrypted plain TCP; they're now wrapped in
TLS by default (`src/tls.rs`), which closes the encryption half of the same
gap — but, same as ROS's own SROS(2) work, closing the *authentication*
half is a real, separate, unfinished piece: nothing here verifies a peer's
certificate against a trust anchor, so an active man-in-the-middle is not
detected. See [SECURITY.md](SECURITY.md) for the precise scope. Recorded
here rather than left for someone else to discover.

**What Axiom doesn't have that ROS does:** an enormous driver/hardware
ecosystem, a real robotics user base and community, rviz/rqt-class tooling,
and — the trade-off from the point above — any dynamic node discovery at
all; every Axiom channel endpoint is a fixed address declared in source.

## Lustre/SCADE — not a flaws comparison, a different trust model on purpose

SCADE Suite (Ansys, formerly Esterel Technologies) and the Lustre language
it's built on are mature, respected tools in their actual niche —
DO-178C-certifiable embedded control software. This section isn't looking
for a defect; there isn't a fair one to report. It's the honest reason
Axiom isn't attempting to compete on avionics certification, and what it
offers instead.

- **Lustre/SCADE are built on the synchronous hypothesis**: reactions to
  input are modeled as instantaneous, computed in lockstep ticks of one or
  more logical clocks
  ([Wikipedia, "Synchronous programming language"](https://en.wikipedia.org/wiki/Synchronous_programming_language);
  canonically, Benveniste et al., ["The Synchronous Languages 12 Years
  Later," Proc. IEEE, 2003](https://www.di.ens.fr/~pouzet/cours/mpri/synch_ProcIEEE_2002.pdf)).
  That's exactly the right model for a tightly clocked control loop, and a
  mismatched one for loosely coupled, asynchronously scheduled components
  with independent clocks — which is what Axiom's strata (tokio tasks,
  each on its own period) are.
- **DO-178C certification is expensive and slow by design, not incidental.**
  Industry figures put certification-grade software development at "on the
  order of $100 per line of code" and "months or years"
  ([Avionics Today, quoting RTI](https://interactive.aviationtoday.com/avionicsmagazine/february-2017-march-2017/do-178c-software-for-nextgen-avionics-uavs-and-more/)),
  with DAL-C-level effort estimated around 35% higher than an already-more-
  rigorous DAL-D baseline
  ([AFuzion, "DO-178C Costs vs Benefits"](https://afuzion.com/do-178c-costs-versus-benefits/)).
  It also certifies a whole organizational process, not just a tool or a
  binary. SCADE Suite itself is closed-source and commercially licensed —
  Ansys's own product and trial pages require a sales conversation or a
  time-boxed registration-gated trial, not a `git clone`
  ([ansys.com/products/embedded-software/ansys-scade-suite](https://www.ansys.com/products/embedded-software/ansys-scade-suite),
  [scade-trial](https://www.ansys.com/products/embedded-software/ansys-scade-suite/scade-trial)).

**Axiom's answer isn't "we're DO-178C certified too" — it doesn't claim
that, at any DAL level, for any domain.** The honest alternative it offers
instead is a different kind of trust, assembled from three things already
shipped, not promised: a precisely stated, audited determinism claim with
its own falsification attempts on the record
([DETERMINISM.md](DETERMINISM.md), two real bugs found and fixed while
writing it); continuous, coverage-guided fuzzing of the parser and type
checker with three real stack-overflow crashes found, fixed, and pinned by
regression tests ([FUZZING.md](FUZZING.md)); and a generated SBOM, a
byte-for-byte reproducible build, and signed build provenance
([PROVENANCE.md](PROVENANCE.md)). None of that is a substitute for a DAL-A
safety case — it doesn't touch requirements traceability, structural code
coverage analysis, or tool qualification, which is most of what DO-178C
actually is. What it is: verifiable by anyone, for free, without engaging a
certification body or Ansys's sales team — engineering claims you can
falsify yourself instead of a certificate you have to trust.

## What Axiom doesn't have, full stop

Stated with the same directness as the rest of this document, not buried:
no production deployments, no track record at scale, a small (effectively
solo, at time of writing) set of contributors, no independent security
audit, no certification of any kind in any regulated domain, and an
ecosystem — libraries, tooling, community answers to hard questions — that
doesn't exist yet next to any of the four projects above. The comparisons
in this document are about specific, narrow, sourced technical points, not
a claim that Axiom is a mature replacement for any of them today.
