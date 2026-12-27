# Calibration samples

Schema 27 calibration uses the frozen 15-repo manifest (`calibration/corpus.toml`) and offline protocol ([calibration/README.md](https://github.com/LyleMi/Reforge/blob/main/calibration/README.md)). Exact commits, language strata, and licenses are committed; third-party trees and full reports live in CI artifacts.

Historical 5-site Dataflow notes are regression context only and do not satisfy promotion gates (≥40 candidates / 5 repos, ≥20 quiet sites / 3 repos, ≤25% repo share, Wilson bounds, two-reviewer agreement, fixture recall, honest unsupported coverage). All core rules remain `preview`/off; self-analysis is regression-only.

```sh
reforge-calibrate corpus {validate,matrix} --manifest calibration/corpus.toml
reforge-calibrate verify-promotion --corpus calibration/corpus.toml
```

`verify-promotion` passes with `promotion_candidates: 0` while all rules remain preview/off; promoting any rule/language requires complete corpus audits and digest-bound eligible summaries.
