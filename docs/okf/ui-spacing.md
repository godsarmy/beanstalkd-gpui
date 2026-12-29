---
type: Specification
title: Beanstalkd GPUI spacing
description: Align window and pane edges and standardize widget spacing while preserving the existing layout.
status: proposed
tags:
  - gpui
  - ui
---

# Beanstalkd GPUI spacing

Implement a spacing-only pass on the existing Rust and GPUI Kit desktop app. A user should find every control in the same place relative to its neighbors. Preserve the current layout whenever a spacing target conflicts with it. Keep the smallest necessary exception and report it with a screenshot.

## Layout contract

- Change padding, margins, gaps and the shared calculations that derive those distances. Small shifts caused directly by these changes are expected. Keep each widget in its current panel, group, row and order for the same content and window size. Preserve leading, centered and trailing alignment.
- Keep the tab strip, server header, workspace and bottom Activity strip in that order. Keep the Tubes and Jobs headings and forms pinned, the same pane divider position, inline tube expansion, job card structure and independent scrolling.
- Preserve control heights, button sizes, hit targets, dialog dimensions, typography, colors, icons, text, focus order, shortcuts and behavior. Keep existing fixed field widths. Flexible fields may use the space available between corrected edges.
- Preserve the **900 × 700** default and **520 × 320** minimum. The running code at `13368f8` is the reference for layout. Older development milestones describe some earlier designs.

| Viewport width | Required behavior |
| --- | --- |
| Below 800 px | One pane at a time with **Jobs** and **Back to tubes** |
| 800–1079 px | Two panes, Tubes at 44% with labeled counts below each name |
| 1080 px and above | Two panes, Tubes at 46% with a 480 px minimum and the existing count-column fallback |

Keep the filter and sort stacking threshold at 24 rem of tube pane width, the short dashboard treatment below 470 px height and the existing composer height rules. Preserve current wrapping, truncation and scroll behavior. Do not change breakpoints to make a spacing target fit.

## Spacing scale

Use GPUI rem-based helpers or theme tokens. The numbers below are logical pixels at the default 16 px rem. Use the same scale in light and dark appearances.

| Default | GPUI examples | Use |
| --- | --- | --- |
| 4 px | `gap_1()`, `py_1()` | Heading to control, tile gaps, tightly grouped controls, compact vertical padding |
| 8 px | `gap_2()`, `px_2()` | Window and pane side insets, ordinary sibling controls, form groups, cards in a list |
| 12 px | `gap_3()`, `p_3()` | Job card interior, expanded tube indentation, spacing between sections inside a panel |
| 16 px | `gap_4()`, `p_4()` | Dialog content inset and separation of major groups |

The parent owns the gap between siblings. Each component owns its interior padding. Apply each edge inset once. Use shared definitions for repeated geometry. Preserve intentional nesting, compact rows and platform chrome. Avoid global replacements or per-widget pixel offsets.

## Changes by surface

### 1. Align window edges and header

In `src/connections.rs` (`Connections::render`) and `src/main.rs` (`server_header`, `server_summary`, `connection_error`, `activity_footer`):

- The tab strip uses 16 px on each side, the welcome content 20 px and the dashboard 8 px. Use **8 px horizontal insets** for these top-level surfaces. Give the welcome content 16 px above and below. Keep full-width dividers flush to the window.
- **Refresh** currently touches the divider below the tabs. In the connected view, redistribute the existing 8 px below the tabs into 4 px above the divider and 4 px below it. Keep the combined strip and header height unchanged. Apply the same treatment to **Retry**.
- Align the server address, outer summary tile edges, pane controls at the window edges and bottom status content. Keep 4 px between summary tiles and 8 px between ordinary toolbar buttons. Preserve internal button padding.

### 2. Align pane content and scrolling regions

In `src/main.rs` (`Dashboard::render`, `scroll_body`, `tube_toolbar`, `tube_rows`, `activity_footer`) and `src/lookup.rs` (`JobLookup::form`, `results`):

- Measure from the inside of each pane boundary. Align the heading, input frame, empty state and outer row or card edge to the same **8 px leading inset**. Preserve the 4 px heading-to-form gap. Align Activity timestamps with the status strip's leading edge.
- The scroll bodies reserve a 1 px focus border in addition to content padding. Count it inside the target inset. At 900 px wide, the job input starts at x=404 and the first card at x=405. Both should start at the input edge. Keep the focus indicator visible and stationary when tabbing.
- Preserve the extra 8 px trailing scrollbar allowance in the lists and Activity history. Keep it stable when content starts or stops overflowing. Keep scrollbars against the scrolling region's edge and leave the toolbar's trailing inset at 8 px.
- The wide tube column header currently compensates with fixed 5 px and 13 px offsets. Derive the header and row alignment from the same row padding, focus border and scrollbar allowance. Keep the right edge of each count aligned with its column heading. Recheck the metric width calculations at the layout boundaries.

### 3. Normalize expanded tubes and job cards

In `src/main.rs` (`expanded_tube`, `tube_actions`, `tube_stats`), `src/lookup.rs` (`job_card`, `render_job`), `src/jobs.rs` (`job_action_row`) and `src/preview.rs` (`Viewer`):

- Align **Actions** and **Stats** at the existing 12 px indentation inside the expanded row. Replace the two adjacent 8 px section paddings with one 12 px gap. Keep 8 px above the first section and below the last. Count the existing bottom wrapper padding in that total.
- Use 8 px between equivalent action buttons where the same controls still fit on each line. Keep 4 px for dense groups where widening the gaps changes wrapping. Preserve the Peek group and the Reserve/Pause/Kick group. At 820 px wide **Peek Buried** already wraps. At 900 px all three Peek buttons share a line.
- Reduce job card padding and major internal gaps from 16 px to 12 px. Keep 8 px between cards, 4 px between metric tiles, 8 px inside the payload preview and 12 px from the footer divider to its buttons. Preserve the preview's scrollbar clearance and height limit. Check ready and reserved cards.

### 4. Align dialog fields and footers

In `src/connections.rs` (`editor_form`) and `src/jobs.rs` (`Composer::render`), the scrolling body reserves 12 px on the right even when the form fits. Full-width fields end 12 px before the footer's right edge.

- Use the dialog's existing 16 px inner inset. Align full-width input frames and the last field in the numeric row with the trailing action button. Keep the Port field narrow. Keep 8 px between field groups and between footer buttons.
- Place scrollbar clearance within the available margin where possible. If a gutter is required, apply it consistently to the form and footer. Keep footer buttons accessible at minimum height, including when validation appears. Check New connection, Rename server and Send job.

## Baseline screenshots

These are **before** views from macOS at 1× with temporary settings and local sample data. Reproduce the populated dashboard with `seed_dashboard(port, "Invoice", 18)` from `tests/desktop_reservation.py` on an isolated Beanstalkd instance. Connect by command-line address, expand `batch-00` and choose **Peek Ready**. Compare geometry with matching content. Timestamps, ports and job ages will vary.

| Reference | What to compare |
| --- | --- |
| [Welcome](ui-spacing/welcome.png) · [New connection](ui-spacing/connection.png) | Window and form edges |
| [520 × 320](ui-spacing/minimum.png) | Available list space with the tube collapsed |
| [820 × 700](ui-spacing/stacked.png) | Stacked sort control and wrapped actions |
| [900 × 700 light](ui-spacing/job.png) · [dark](ui-spacing/dark.png) | Default layout, pane edges, expanded tube and job card |
| [1280 × 800](ui-spacing/wide.png) · [Activity](ui-spacing/activity.png) | Count columns, scrolling regions and footer |
| [Send job](ui-spacing/composer.png) | Field and footer alignment |

## Acceptance checks

- [ ] Compare matched before/after captures at the four reference sizes. Check 799/800 and 1079/1080 px widths, and 469/470 px heights. Confirm unchanged pane widths, widget order, line breaks and compact navigation.
- [ ] At 520 × 320 the first tube row is already partially clipped. Preserve or increase its visible area without shrinking controls or moving widgets. Check the Jobs view, both scroll directions and dialog footers.
- [ ] Measure control frames and pane edges, excluding glyph shapes and shadows. Intended equal edges and gaps must resolve to the same rendered pixel. Verify light and dark modes, keyboard focus and a second display scale when available.
- [ ] Exercise empty, filtered, offline, expanded, reserved and overflowing states. Check long names, multiple job cards, long payloads, server details and Activity. Verify no new clipping, overlap, focus jumps or scrolling of the wrong pane.
- [ ] Run `cargo fmt --all -- --check`, `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`. On a suitably configured macOS desktop, run `python3 tests/desktop_reservation.py` with the prerequisites in the README.
- [ ] Return the changed files, matched screenshots, measured spacing changes, layout exceptions and test results. Identify any checks that could not be run.

## Verification results

- Implementation commit `6c570d6` passed formatting, Clippy and all 25 Rust tests, including the live Beanstalkd test.
- GPUI driver captures covered the reference sizes, responsive breakpoints, light and dark appearances, ready and reserved cards, dialogs and the offline view. The driver also confirmed that scrolling Tubes leaves the Jobs card in place and that Escape closes Activity and restores focus to its button.
- Tube actions retain 4 px gaps to preserve wrapping. At 520 × 320 the first tube row remains partially clipped, matching the baseline.
- The native desktop regression is pending. Its helper reported that Screen Recording and Accessibility access are required. The connected displays use the same scale, so a second-scale check is also pending.
