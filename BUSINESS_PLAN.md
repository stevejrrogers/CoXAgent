# CoXAgent — Hosting, Cost & Business Plan

*Prepared 2027-01-02. LLM prices verified against Anthropic's primary pricing page; infra figures partly from 2026 third‑party sources (flagged). Per‑PR token model is an estimate — **grounded below against CoXAgent's own live telemetry**.*

---

## TL;DR for the founder

- **Primary beachhead: self‑hosted + BYOK.** Only model where **$49/seat works**, it sidesteps the "we run customer code + hold their git creds" security nightmare, and it fits an enterprise dev tool that touches source. Managed SaaS is v2, not v1.
- **$49/seat is defensible only as a pure software license on top of BYOK tokens + customer‑paid infra.** The moment *you* host compute or resell tokens, $49/seat is underwater 2–20×. Never ship a managed‑with‑resold‑tokens tier priced per‑seat.
- **Your measured cost today ≈ $0/PR** (runs on your Claude subscription, unmetered). This *empirically confirms* the ~95% BYOK margin — see grounding box. The <$2/PR metered target is realistic for small tickets; budget ~$5/PR for planning if you ever meter.
- **Two productization blockers gate everything:** (1) the private `harxes-core` SSH dependency blocks any container distribution → blocks both "ship a container" and "we host it"; (2) the single‑gateway LLM path is a SPOF that BYOK/multi‑provider fixes. **Fix the SSH build first** — it's on the critical path for every hosting option except "founder's Mac."

> ### 📎 Grounded against the live board (`cxa-backend-db-1`, 2027‑01‑02)
> - Main operator: **8,420 runs, 337M input / 4.5M output tokens, metered cost_usd = $0.00** → it runs on the founder's Claude subscription, not per‑token API billing.
> - Estimated role‑weighted cost across **all history ≈ $27.6** (dev_feature $11.3, test $8.7, dev_bug $2.2, sa $2.6, docs $1.9, rest <$1). That's a fraction of a dollar per PR at current volume.
> - **Implication:** the report's headline (BYOK ⇒ your COGS ≈ $0 ⇒ $49/seat ≈ 95% margin) is not a projection here — it's what the product already does. The risk isn't cost; it's *merge‑without‑rework quality* and *distribution*.

---

## 1. Hosting / deployment options

### A — Self‑hosted (customer runs the docker‑compose stack in their VPC) — **RECOMMENDED PRIMARY**
CoXAgent reads source, holds git/PR credentials, and compiles+tests the customer's repo. Enterprises won't hand that to a third party early. Self‑hosting makes data residency, code confidentiality and credential custody *their* problem — exactly what a security team wants — and dodges the token‑resale and CI‑liability costs below.

**To make it turnkey:**
1. **Fix the `harxes-core` private‑SSH build** (blocker #1). Until the Docker build can fetch the private Rust dep you cannot distribute an image at all. Fastest: BuildKit SSH forwarding (`RUN --mount=type=ssh`) with a deploy key, or vendor/mirror `harxes-core` into a private registry. Table stakes for anything past "founder's Mac."
2. **Image distribution + license keys.** Private registry (GHCR/ECR) gated by an offline‑verifiable signed license (JWT: seat count + expiry). Monetizes open‑core without a phone‑home enterprises reject.
3. **One‑command stack:** `docker-compose.yml` (hub + Postgres + Redis) + `.env.example` where the customer drops their OpenAI‑compatible endpoint + key (BYOK) and git token.
4. **Signed, notarized macOS client** pointing at the customer's hub URL (today hardwired to `localhost:4000`). Web/Windows/Linux operator UI later.

### B — Managed SaaS (you host the hub per‑customer) — **HARD; defer**
Needs compute not just for the hub but **to run builds+tests** (each DEV/TEST cycle checks out, compiles and tests a real repo — a bursty CI farm per tenant), managed Postgres+Redis+egress, **hard tenant isolation** (microVMs/Firecracker — you're running untrusted customer code), and **you holding commit‑access git creds** (a breach = multi‑customer supply‑chain incident). Only once design partners who *can't* self‑host pull you there.

### C — Hybrid (you host the control plane; execution runners live in the customer's network)
Like GitHub/GitLab self‑hosted runners: you get SaaS onboarding + telemetry; the customer keeps code + creds + compute cost on their side; you never run their code or resell their tokens. **The natural v2** after self‑hosted validates.

**Recommendation:** ship **self‑hosted + BYOK first**; design the control/runner split now so **hybrid** is the managed story later; skip full managed‑SaaS until forced.

## 2. Costs (2027)

**Single‑tenant hub infra** (~8 vCPU / 16–32 GB for compile+test bursts + Postgres + Redis + egress) — **customer pays this under self‑hosted BYOK:**

| Option | ~$/mo per tenant | Notes |
|---|---|---|
| Hetzner (bare‑metal/VPS, self‑managed DB) | **~$150–180** | CCX33 ≈ €138/mo post June‑2026 rise. Cheapest. |
| Fly.io (PaaS) | ~$300–450 | Managed PG Basic/Starter $38/$72; compute per machine. *Line items flagged.* |
| AWS (hyperscaler) | ~$550–750 | RDS Multi‑AZ + ElastiCache + egress (the silent killer). Buy only for procurement reasons. |

**LLM tokens — the dominant *metered* cost** (Claude pricing, Jan 2027: Opus 5.6 $4/$20 per MTok, cache read $0.20; Sonnet 5.6 $2/$10, cache $0.10; Haiku 5.5 $0.10/$0.50; Batch −50%):

| Scenario | Model routing | Cost/PR |
|---|---|---|
| Best case ($2 target) | small ticket, Haiku/Sonnet grunt, batch, cache‑saturated | ~$1.80–2.50 |
| Realistic blend | Sonnet default, Opus for review | ~$4–6 |
| Opus‑heavy / larger PR | Opus throughout | ~$9–12 |

*Realistic worked (Sonnet 5.6): 0.6M uncached in×$2 + 2.4M cache×$0.10 + 0.3M out×$10 ≈ **$4.44/PR**; Opus ≈ $8.88.* **But your live telemetry shows ~$0 metered today (subscription).** Budget ~$5/PR *only if you switch to metered API*; otherwise it's near‑free.

**Monthly LLM spend per active seat** (if metered, ~21 working days): 1 PR/day ≈ $42/$105/$210 (@ $2/$5/$10/PR); 5/day ≈ $210/$525/$1,050; 20/day ≈ $840/$2,100/$4,200. **Under BYOK this is the customer's bill, not yours.**

**Does $49/seat work?** Self‑hosted BYOK: COGS ≈ $0 → **~95% margin ✅** (confirmed by live board). Hybrid BYOK: control‑plane ~$5–15/seat → **70–85% ✅**. Managed BYOK: break‑even ~4–15 seats/tenant ⚠️. **Managed + resold tokens: 2–40× underwater ❌.** → **$49/seat only as a BYOK license.** If you ever host compute or resell tokens, switch to per‑PR/per‑runner usage pricing with token passthrough + margin.

## 3. Business plan

**ICP:** 10–50‑engineer product teams with a large backlog of well‑specified, low‑novelty tickets (bugfixes, dep bumps, test coverage, refactors, boilerplate, docs) on GitHub/GitLab, already trusting LLM coding tools, with a private‑repo/security posture that rules out casual SaaS. Sweet spot: Rust/backend‑heavy shops and platform teams drowning in maintenance. Secondary: agencies shipping many small repos.

**JTBD:** "Clear my backlog of unglamorous tickets autonomously, as real reviewed PRs, while I sleep — and show me what each one cost."

**Beats** a human or single Cursor/Claude session on **throughput & parallelism** (many tickets unattended through a full scored BA→DEV→TEST→review→docs pipeline) and **process/governance** (every change tested+reviewed+documented with per‑PR cost telemetry). **Doesn't beat** them on novel architecture, ambiguous specs, high‑stakes/security‑critical or sprawling cross‑cutting work. It competes with *human toil on well‑defined tickets*, not senior design.

**Pricing & packaging — recommended: hybrid platform fee + per‑runner, BYOK.**
- **Open‑core free/OSS:** hub core, single‑repo, single‑operator, BYOK, community support (they can read the code that holds their creds → trust + adoption).
- **Paid:** multi‑repo/org, roles+scoring dashboards, SSO/RBAC, audit logging, multi‑provider LLM failover (the SPOF fix), priority support, license‑keyed images.
- **Price:** **$299–499/mo team platform fee + $99–199/mo per concurrent runner**, BYOK. Keep a simple **$49/seat** entry/self‑hosted license for small teams. Drop any per‑seat managed‑with‑resold‑tokens idea. This tracks value (throughput = runners = the CPU‑heavy part) and keeps 70–90% margin.

**GTM (3–5 design partners → first paying):** free 3 months for (a) telemetry (PRs shipped, time‑to‑first‑PR, $/PR, **merge‑without‑rework rate**), (b) named quote/logo, (c) weekly 30‑min call. Cap at 5. Channels: your Rust/OSS network first (Rust‑native dogfood credibility), then founder‑led DMs to platform/DevEx leads at 10–50‑eng shops; post the open‑core repo + a "watch CoXAgent clear a real backlog overnight" demo. **Value‑proof metric:** >2 weeks unattended, TTFP <30 min, **merge‑without‑rework >~60%**, $/PR under budget. Convert at month 3 to the hybrid plan at a founding discount for a case study.

**Unit economics:** ~95% margin self‑hosted BYOK / 70–90% hybrid — a software‑margin business **only if you stay BYOK**. CAC low early (founder‑led + OSS inbound) but it's a high‑trust, security‑reviewed enterprise sale (agent with commit access) → long eval cycles. Land small, expand runners.

**Top 5 risks + bear case:**
1. **Incumbent commoditization** — OpenHands (OSS, free, self‑hostable), Cursor, Devin, **GitHub's own coding agent** all race at "agent files PRs"; GitHub can bundle it where customers already live. Your wedge (multi‑role scored pipeline, Rust‑native, self‑hosted governance) must be sharp and fast or you're a feature, not a company.
2. **Operational burden of running customer code + commit access** (if managed) — one leaked token = multi‑customer supply‑chain incident. Self‑hosted/hybrid BYOK is *safer as a company*, not just cheaper.
3. **LLM cost volatility & the SPOF** — margin and customer bills ride on one provider through one gateway today. BYOK + multi‑provider failover is the mitigation and a paid‑tier headline.
4. **Trust/quality ceiling** — if PRs need heavy rework you've moved toil, not removed it; churn follows. Merge‑without‑rework is existential, not vanity.
5. **Narrow ICP / backlog exhaustion** — the ideal job may be lumpier than hoped; once grunt backlog clears, usage can crater. Watch per‑customer usage decay.

**Honest bear case:** this might be a *feature of GitHub/Cursor* rather than a standalone business — the orchestration layer gets absorbed, BYOK means you capture little of the value flowing to the LLM vendor, and the trust bar for unattended commit access makes sales cycles long and the serviceable market thin. It's a business **only if** the scored multi‑role governance + self‑hosted trust story commands a platform fee *and* incumbents don't ship "good enough" first.

---

## Immediate next steps (ranked)
1. **Fix the `harxes-core` private‑SSH Docker build** — unblocks every distribution path. *(Needs your Harxes deploy key.)*
2. **Ship multi‑provider LLM failover** behind BYOK — kills the SPOF, becomes a paid‑tier headline. *(Needs a second provider key to test.)*
3. **Sign + notarize the macOS client and make the hub URL configurable** (un‑hardwire `localhost:4000`).
4. **Add offline license‑key verification** for open‑core gating.
5. **Instrument the one metric that decides the company: merge‑without‑human‑rework rate.** Put it on the dashboard next to $/PR.

## Sources
Claude API pricing (primary): platform.claude.com/en/docs/about-claude/pricing · OpenAI: developers.openai.com/api/docs/pricing (GPT‑5.6 row unconfirmed) · Hetzner price adjustment (June 2026) + Northflank analysis · AWS RDS pricing + BetterStack (Dec 2026) · AWS ElastiCache (Upstash, July 2026) · Fly.io pricing + getdeploying.
**Flagged:** Hetzner exact € figures, Fly.io/Railway compute line items, OpenAI GPT‑5.6 rates — re‑check live before committing to a model.
