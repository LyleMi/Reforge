# Agent-code Playground

Demonstrates three structural regressions coding agents introduce in working patches. Each scenario pairs a before/after fixture verified at docs build time (`0` Issues before, `1` expected Issue after) and runs fully client-side with zero uploads, loading compact `report.json` sidecars alongside full standalone HTML reports.

| Habit | Scenario | Rule | Analysis | Language |
| --- | --- | --- | --- | --- |
| Boundary shortcut | Bypasses the service layer | `reforge.dataflow.adapter_flow_bypass` | Dataflow | TypeScript |
| Copy and tweak | Duplicates shared validation | `reforge.codebase.shadowed_abstraction` | Codebase | Python |
| Reuse at any cost | Reuses a helper, closes a loop | `reforge.codebase.dependency_cycle` | Codebase | TypeScript |

Inspect the **Patch**, **Repository context**, **Full source**, **Config**, and **Command** tabs, click any evidence location to jump straight to the matching line, or open the complete generated schema 28 HTML report (`EN` / `中文`).

[Open the Playground](playground/)
