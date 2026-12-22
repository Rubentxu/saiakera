#!/usr/bin/env python3
"""SAI-160 browser consumer check over a generated Director compare sheet.

Generate the sheet first (from the repository root), then run:

    cargo build --release --locked
    ./target/release/saiakera lab --director --compare \
        docs/examples/action-cinema/harbor/film.json \
        docs/examples/action-cinema/harbor/film-repaired.json \
        /tmp/director-compare.html
    python3 tests/sai160_browser_check.py /tmp/director-compare.html

What it proves, in a real Chromium (Playwright when available):

* keyboard selection of the same montage frame in both
  candidates, native verdicts, and a not-measured side that is
  named instead of zeroed (AC1);
* with no WebMCP provider injected, the page reports WebMCP as
  unavailable and the local comparison keeps working with no
  external request (AC3);
* with a *simulated* ``navigator.modelContext`` injected by this
  script, exactly the two bounded tools register and return the
  same shot, montage frame, reason and coverage as keyboard
  selection (AC2/AC4 code path). A simulated provider is NOT
  browser WebMCP support: the report prints REAL-WEBMCP
  separately and this environment's Chromium exposes no
  ``navigator.modelContext``, so real-provider support stays
  NOT_RUN here;
* stale and foreign references return the SDK error codes, an
  expired event still reference starts no render (there is no
  render tool and no request leaves the file), untrusted labels
  render as text only, and a payload without the optional
  alternatives index degrades to the existing local review.

Exit codes: 0 = every check passed, 1 = a check failed,
3 = NOT_RUN (Playwright/Chromium unavailable).
"""

import json
import sys
import tempfile
from pathlib import Path

RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, bool(ok), detail))
    print(f"CHECK {name} {'PASS' if ok else 'FAIL'} {detail}".rstrip())
    return bool(ok)


def load_payload(html_text):
    marker = "const data="
    start = html_text.index(marker) + len(marker)
    data, _ = json.JSONDecoder().raw_decode(html_text[start:])
    return data, start


def write_mutated(html_text, mutate, out_path):
    data, _ = load_payload(html_text)
    mutate(data)
    marker = "const data="
    start = html_text.index(marker) + len(marker)
    _, end = json.JSONDecoder().raw_decode(html_text[start:])
    dumped = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    Path(out_path).write_text(html_text[:start] + dumped + html_text[start + end :])


def main():
    if len(sys.argv) != 2:
        print("usage: sai160_browser_check.py DIRECTOR-COMPARE.html")
        return 2
    source = Path(sys.argv[1])
    if not source.is_file():
        print(f"NOT_RUN input missing: {source}")
        return 3
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("NOT_RUN playwright is not installed in this environment")
        return 3

    html_text = source.read_text(encoding="utf-8")
    payload, _ = load_payload(html_text)
    index = payload.get("alternatives")
    if not index:
        check("embedded alternatives index", False, "payload carries no alternatives index")
        return 1
    frames = {f["montage_frame"]: f for f in index["frames"]}
    one_sided = next(f for f in index["frames"] if bool(f.get("before")) != bool(f.get("after")))
    both_sided = next(f for f in index["frames"] if f.get("before") and f.get("after"))
    before_rev = index["before_revision"]
    stale_ref = both_sided["before"]["still_ref"].rsplit(":", 1)[0] + ":" + "0" * 64
    good_ref = both_sided["before"]["still_ref"]

    with tempfile.TemporaryDirectory(prefix="sai160-browser-") as tmp:
        tmp = Path(tmp)

        def mutated(name, fn):
            out = tmp / name
            write_mutated(html_text, fn, out)
            return out

        def events_variant(data):
            rev = "a" * 64
            data["alternatives"]["events"] = [{
                "event_id": "uno:occlusion-peak", "shot": "uno", "subject": "sol",
                "montage": 19, "local": 19, "world": 19, "reason": "occlusion-peak",
                "evidence_ref": f"sai-review-evidence/v1:uno:occlusion-peak:{rev}",
                "still_ref": f"sai-review-still/v1:19:{rev}",
                "pose_digest": "d" * 64,
            }]
            data["alternatives"]["review_revision"] = rev
            data["alternatives"]["review_coverage"] = {
                "kind": "review_selection", "covers_all_frames": False,
                "complete_interval_check": False, "checked_frames": 84, "total_frames": 84,
            }

        def untrusted_variant(data):
            data["alternatives"]["candidates"][0]["subjects_unknown"] = [
                '<img src=x onerror="window.__pwned=1">'
            ]

        def noindex_variant(data):
            data.pop("alternatives", None)

        expired = tmp / "events.html"
        events_path = mutated("events.html", events_variant)
        untrusted_path = mutated("untrusted.html", untrusted_variant)
        noindex_path = mutated("noindex.html", noindex_variant)

        with sync_playwright() as pw:
            try:
                browser = pw.chromium.launch(headless=True)
            except Exception as exc:  # noqa: BLE001 - reported as NOT_RUN
                print(f"NOT_RUN chromium launch failed: {exc}")
                return 3

            def new_page(simulate=None, deny=False):
                page = browser.new_page()
                requests = []
                page.on("request", lambda r: requests.append(r.url))
                if simulate == "ok":
                    page.add_init_script(
                        "window.__tools=[]; navigator.modelContext={"
                        "registerTool: async (t)=>{window.__tools.push(t);}};"
                    )
                elif simulate == "deny":
                    page.add_init_script(
                        "window.__tools=[]; navigator.modelContext={"
                        "registerTool: async (t)=>{window.__tools.push(t);"
                        "const e=new Error('denied'); e.name='NotAllowedError'; throw e;}};"
                    )
                return page, requests

            def external(requests):
                return [u for u in requests if not u.startswith(("file:", "data:"))]

            # --- AC1/AC3: real Chromium, no WebMCP provider. ---
            page, requests = new_page()
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(source.resolve().as_uri())
            page.wait_for_timeout(300)
            probe = page.evaluate("""() => ({
                modelContext: typeof navigator.modelContext,
                webdriver: navigator.webdriver,
                alternatives: typeof window.SaiakeraAlternatives,
                selected: window.SaiakeraAlternatives ? window.SaiakeraAlternatives.selectedMontage() : null,
                pressed: [...document.querySelectorAll('#alt-frames button')]
                    .filter(b=>b.getAttribute('aria-pressed')==='true').map(b=>b.dataset.montageFrame),
                status: document.getElementById('alt-webmcp-status')?.textContent || '',
                detail: document.getElementById('alt-detail')?.textContent || '',
            })""")
            check("real chromium exposes no WebMCP provider here",
                  probe["modelContext"] == "undefined",
                  f"modelContext={probe['modelContext']} (real-provider support is NOT_RUN in this environment)")
            check("page without WebMCP still offers alternatives",
                  probe["alternatives"] == "object" and probe["selected"] == index["frames"][0]["montage_frame"],
                  f"selected={probe['selected']}")
            check("unavailable WebMCP is reported, local UI intact",
                  "unavailable" in probe["status"] and not errors,
                  probe["status"].strip()[:90])

            # Keyboard walk with real Tab/arrow/Enter presses.
            page.keyboard.press("Tab")
            reached = False
            for _ in range(24):
                in_group = page.evaluate(
                    "() => !!document.activeElement?.closest?.('#alt-frames, #alt-events')"
                )
                if in_group:
                    reached = True
                    break
                page.keyboard.press("Tab")
            check("Tab reaches the alternatives selector", reached)
            first = index["frames"][0]["montage_frame"]
            page.keyboard.press("ArrowRight")
            sel = page.evaluate("() => window.SaiakeraAlternatives.selectedMontage()")
            focus = page.evaluate("() => document.activeElement?.dataset?.montageFrame")
            check("ArrowRight selects the next frame in both candidates",
                  sel == index["frames"][1]["montage_frame"] and str(sel) == focus,
                  f"selected={sel} focus={focus}")
            page.keyboard.press("ArrowLeft")
            sel = page.evaluate("() => window.SaiakeraAlternatives.selectedMontage()")
            check("ArrowLeft returns", sel == first, f"selected={sel}")
            page.keyboard.press("End")
            sel = page.evaluate("() => window.SaiakeraAlternatives.selectedMontage()")
            check("End selects the last retained frame",
                  sel == index["frames"][-1]["montage_frame"], f"selected={sel}")
            page.keyboard.press("Enter")  # activation by keyboard keeps selection
            page.locator(f"#alt-frames button[data-montage-frame='{both_sided['montage_frame']}']").focus()
            page.keyboard.press("Enter")
            detail = page.locator("#alt-detail").inner_text()
            check("both-sided frame shows both measured sides",
                  "measured (contact_sheet" in detail and f"F{both_sided['montage_frame']}" in detail,
                  detail.replace("\n", " | ")[:140])
            check("native verdicts are shown for both candidates",
                  "Native verdict before:" in detail and "Native verdict after:" in detail)
            page.locator(f"#alt-frames button[data-montage-frame='{one_sided['montage_frame']}']").focus()
            page.keyboard.press("Enter")
            detail = page.locator("#alt-detail").inner_text()
            missing_side = "after" if not one_sided.get("after") else "before"
            check("one-sided frame names the unmeasured side",
                  f"not measured at F{one_sided['montage_frame']}" in detail
                  and "has not been measured" in detail
                  and "alt-missing" in page.content(),
                  f"missing={missing_side}")
            check("no external requests during local use", not external(requests),
                  f"requests={len(requests)} external={external(requests)}")
            page.close()

            # --- AC2/AC4 code path: SIMULATED provider (not real support). ---
            page, requests = new_page(simulate="ok")
            page.goto(source.resolve().as_uri())
            page.wait_for_timeout(300)
            tools = page.evaluate("""() => window.__tools.map(t => ({
                name: t.name, props: Object.keys(t.inputSchema.properties || {}),
                closed: t.inputSchema.additionalProperties === false,
                desc: t.description.slice(0, 40),
            }))""")
            names = [t["name"] for t in tools]
            check("simulated provider registers exactly two bounded tools",
                  names == ["saiakera_inspect_alternative", "saiakera_select_review_frame"]
                  and all(t["closed"] for t in tools),
                  f"SIMULATED provider only, tools={names}")
            inspected = page.evaluate(
                "async (ref) => { const t = window.__tools.find(t=>t.name==='saiakera_inspect_alternative');"
                " return await t.execute({reference: ref}); }",
                good_ref,
            )
            b102 = both_sided["before"]
            check("WebMCP inspect returns SDK identity for the still",
                  inspected.get("montage_frame") == both_sided["montage_frame"]
                  and inspected.get("shot") == b102["shot"]
                  and inspected.get("candidates", [{}])[0].get("measure", {}).get("still_ref") == good_ref,
                  f"shot={inspected.get('shot')} montage={inspected.get('montage_frame')}")
            selected_tool = page.evaluate(
                "async (m) => { const t = window.__tools.find(t=>t.name==='saiakera_select_review_frame');"
                " return await t.execute({montage_frame: m}); }",
                one_sided["montage_frame"],
            )
            kb_detail = page.evaluate(
                "(m) => window.SaiakeraAlternatives.selectReviewFrame(m)",
                one_sided["montage_frame"],
            )
            check("WebMCP selection equals keyboard selection",
                  selected_tool == kb_detail
                  and page.evaluate("() => window.SaiakeraAlternatives.selectedMontage()") == one_sided["montage_frame"])
            stale = page.evaluate(
                "async (ref) => { const t = window.__tools.find(t=>t.name==='saiakera_inspect_alternative');"
                " return await t.execute({reference: ref}); }",
                stale_ref,
            )
            foreign = page.evaluate(
                "async (ref) => { const t = window.__tools.find(t=>t.name==='saiakera_inspect_alternative');"
                " return await t.execute({reference: ref}); }",
                "https://evil.example/render",
            )
            check("stale reference denied with the SDK code",
                  stale.get("error", {}).get("code") == "stale_review_reference",
                  str(stale)[:120])
            check("foreign reference denied, no render route exists",
                  foreign.get("error", {}).get("code") == "foreign_review_reference"
                  and not any("render" in n for n in names),
                  str(foreign)[:120])
            check("no external requests through tools", not external(requests),
                  f"external={external(requests)}")
            page.close()

            # Denied registration: local keyboard path unaffected.
            page, _ = new_page(simulate="deny")
            page.goto(source.resolve().as_uri())
            page.wait_for_timeout(300)
            status = page.locator("#alt-webmcp-status").inner_text()
            page.locator(f"#alt-frames button[data-montage-frame='{both_sided['montage_frame']}']").focus()
            page.keyboard.press("Enter")
            sel = page.evaluate("() => window.SaiakeraAlternatives.selectedMontage()")
            check("denied WebMCP leaves keyboard comparison working",
                  "denied" in status and sel == both_sided["montage_frame"],
                  status.strip()[:90])
            page.close()

            # --- AC4 events: keyboard and tool agree; expired panel denied. ---
            page, requests = new_page(simulate="ok")
            page.goto(events_path.resolve().as_uri())
            page.wait_for_timeout(300)
            page.locator("#alt-events button").first.focus()
            page.keyboard.press("Enter")
            detail = page.locator("#alt-detail").inner_text()
            check("event selection by keyboard returns shot, frame, reason, coverage",
                  "uno:occlusion-peak" in detail and "shot uno" in detail
                  and "F19" in detail and "occlusion-peak" in detail
                  and "covers_all_frames=false" in detail,
                  detail.replace("\n", " | ")[:160])
            ev = page.evaluate(
                "async () => { const t = window.__tools.find(t=>t.name==='saiakera_inspect_alternative');"
                " return await t.execute({reference: 'sai-review-evidence/v1:uno:occlusion-peak:' + 'a'.repeat(64)}); }"
            )
            check("WebMCP event inspection returns the same event",
                  ev.get("montage_frame") == 19 and ev.get("shot") == "uno"
                  and ev.get("reason") == "occlusion-peak"
                  and ev.get("event", {}).get("event_id") == "uno:occlusion-peak",
                  f"shot={ev.get('shot')} montage={ev.get('montage_frame')} reason={ev.get('reason')}")
            expired_result = page.evaluate(
                "async () => { const t = window.__tools.find(t=>t.name==='saiakera_inspect_alternative');"
                " return await t.execute({reference: 'sai-review-still/v1:19:' + 'b'.repeat(64)}); }"
            )
            check("expired panel reference cannot start a render",
                  expired_result.get("error", {}).get("code") == "stale_review_reference"
                  and not external(requests),
                  str(expired_result)[:120])
            page.close()

            # --- AC3: untrusted labels are text; no-index degradation. ---
            page, _ = new_page()
            page.goto(untrusted_path.resolve().as_uri())
            page.wait_for_timeout(300)
            pwned = page.evaluate("() => window.__pwned || null")
            detail = page.locator("#alt-detail").inner_text()
            check("untrusted subject label renders as inert text",
                  pwned is None and "<img src=x onerror" in detail,
                  f"__pwned={pwned}")
            page.close()

            page, _ = new_page(simulate="ok")
            page.goto(noindex_path.resolve().as_uri())
            page.wait_for_timeout(300)
            degraded = page.evaluate("""() => ({
                alt: document.getElementById('alt-frames') !== null,
                handle: typeof window.SaiakeraAlternatives,
                tools: window.__tools ? window.__tools.length : -1,
                h1: document.querySelector('h1')?.textContent || '',
                contact: document.body.textContent.includes('Contact sheet'),
            })""")
            check("absent index degrades to the existing local review",
                  not degraded["alt"] and degraded["handle"] == "undefined"
                  and degraded["tools"] == 0 and "Director View" in degraded["h1"]
                  and degraded["contact"],
                  str(degraded)[:160])
            page.close()
            browser.close()

    failed = [r for r in RESULTS if not r[1]]
    print("REAL-WEBMCP NOT_RUN (no navigator.modelContext in this Chromium; simulated provider checks above prove only the adapter code path)")
    print(f"BROWSER-CHECK result={'FAIL' if failed else 'PASS'} checks={len(RESULTS)} failed={[f[0] for f in failed]}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
