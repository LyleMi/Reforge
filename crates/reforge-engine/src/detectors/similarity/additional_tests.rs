use super::*;

fn options() -> SimilarFunctionOptions {
    SimilarFunctionOptions {
        min_group_size: 3,
        min_tokens: 12,
        threshold: 0.80,
        include_test_similarity: false,
    }
}

#[test]
fn requires_minimum_group_size() -> Result<()> {
    let source = r#"
function alpha(items) {
  let total = 0;
  for (const item of items) {
    total += item.score;
  }
  return total;
}

function beta(records) {
  let sum = 1;
  for (const record of records) {
    sum += record.score;
  }
  return sum;
}
"#;

    let detections = scan_similar_functions(&[SourceFile::new("src/app.js", source)], &options())?;

    assert!(detections.is_empty());
    Ok(())
}

#[test]
fn same_names_with_different_structure_are_not_grouped() -> Result<()> {
    let files = vec![
        SourceFile::new(
            "src/a.js",
            r#"
function process(items) {
  let total = 0;
  for (const item of items) {
    total += item.score;
  }
  return total;
}
"#,
        ),
        SourceFile::new(
            "src/b.js",
            r#"
function process(items) {
  const names = [];
  for (const item of items) {
    names.push(item.name.toUpperCase());
  }
  return names.join(",");
}
"#,
        ),
        SourceFile::new(
            "src/c.js",
            r#"
function process(items) {
  const map = new Map();
  for (const item of items) {
    map.set(item.id, item);
  }
  return map;
}
"#,
        ),
    ];

    let mut strict_options = options();
    strict_options.threshold = 0.95;
    let detections = scan_similar_functions(&files, &strict_options)?;

    assert!(detections.is_empty());
    Ok(())
}

#[test]
fn custom_threshold_changes_detection() -> Result<()> {
    let source = r#"
function alpha(items) {
  let total = 0;
  for (const item of items) {
    if (item.score > 10) total += item.score * 2;
  }
  return total;
}
function beta(items) {
  let total = 0;
  for (const item of items) {
    if (item.score > 10) total += item.score * 2;
  }
  return total;
}
function gamma(items) {
  let total = 0;
  for (const item of items) {
    while (item.active) {
      total += item.score * 2;
      break;
    }
  }
  return total;
}
"#;

    let mut relaxed = options();
    relaxed.threshold = 0.60;
    let mut strict = options();
    strict.threshold = 0.95;

    assert_eq!(
        scan_similar_functions(&[SourceFile::new("src/app.js", source)], &relaxed)?.len(),
        1
    );
    assert!(scan_similar_functions(&[SourceFile::new("src/app.js", source)], &strict)?.is_empty());
    Ok(())
}

#[test]
fn reports_candidate_count() -> Result<()> {
    let scan = scan_similar_functions_report(
        &[SourceFile::new(
            "src/app.js",
            javascript_three_similar_functions(),
        )],
        &options(),
    )?;

    assert_eq!(scan.candidate_count, 3);
    assert_eq!(scan.detections.len(), 1);
    Ok(())
}

#[test]
fn length_ratio_pruning_keeps_matching_group() -> Result<()> {
    let source = javascript_three_similar_functions();

    let detections = scan_similar_functions(&[SourceFile::new("src/app.js", source)], &options())?;

    assert_eq!(detections.len(), 1);
    Ok(())
}

#[test]
fn multiset_pruning_keeps_matching_group() -> Result<()> {
    let source = r#"
function alpha(items) {
  let total = 0;
  for (const item of items) {
    total += item.score;
    total += item.weight;
  }
  return total;
}
function beta(records) {
  let sum = 1;
  for (const record of records) {
    sum += record.score;
    sum += record.weight;
  }
  return sum;
}
function gamma(rows) {
  let acc = 2;
  for (const row of rows) {
    acc += row.score;
    acc += row.weight;
  }
  return acc;
}
"#;

    let detections = scan_similar_functions(&[SourceFile::new("src/app.js", source)], &options())?;

    assert_eq!(detections.len(), 1);
    Ok(())
}

#[test]
fn detects_similar_javascript_arrow_functions_and_function_expressions() -> Result<()> {
    let source = r#"
const alpha = (items) => {
  let total = 0;
  for (const item of items) {
    if (item.score > 10) {
      total += item.score * 2;
    } else {
      total += item.score;
    }
  }
  return total;
};

const beta = function (records) {
  let sum = 1;
  for (const record of records) {
    if (record.score > 20) {
      sum += record.score * 2;
    } else {
      sum += record.score;
    }
  }
  return sum;
};

const gamma = (rows) => {
  let acc = 2;
  for (const row of rows) {
    if (row.score > 30) {
      acc += row.score * 2;
    } else {
      acc += row.score;
    }
  }
  return acc;
};
"#;

    let scan = scan_similar_functions_report(&[SourceFile::new("src/app.js", source)], &options())?;
    assert_eq!(scan.candidate_count, 3, "{scan:#?}");
    assert_eq!(scan.detections.len(), 1, "{scan:#?}");
    assert_eq!(scan.detections[0].metrics[0].value, 3);
    Ok(())
}

#[test]
fn clusters_three_function_chain_regardless_of_input_order() -> Result<()> {
    // Construct A, B, C where A~B (>=0.80) and B~C (>=0.80) but A!~C (<0.80).
    // Forward-only grouping drops {A, B, C} when A precedes B!
    let make_candidate = |name: &str, tokens: Vec<TokenId>| FunctionCandidate {
        family: LanguageFamily::Rust,
        category: FunctionCategory::Function,
        name: name.to_string(),
        path: "src/lib.rs".to_string(),
        line: 1,
        token_counts: extraction::token_counts(&tokens),
        tokens,
    };
    // All three have length 20 (length_ratio = 1.0):
    // A~B shares 17/20 = 0.85 >= 0.80, B~C shares 17/20 = 0.85 >= 0.80, A~C shares 14/20 = 0.70 < 0.80.
    let mut a_tokens = (1..=17).collect::<Vec<TokenId>>();
    a_tokens.extend([101, 102, 103]);
    let b_tokens = (1..=20).collect::<Vec<TokenId>>();
    let mut c_tokens = (1..=14).collect::<Vec<TokenId>>();
    c_tokens.extend([201, 202, 203, 18, 19, 20]);

    let opts = SimilarFunctionOptions {
        min_group_size: 3,
        min_tokens: 10,
        threshold: 0.80,
        include_test_similarity: true,
    };

    for order in [
        vec![
            make_candidate("a", a_tokens.clone()),
            make_candidate("b", b_tokens.clone()),
            make_candidate("c", c_tokens.clone()),
        ],
        vec![
            make_candidate("a", a_tokens.clone()),
            make_candidate("c", c_tokens.clone()),
            make_candidate("b", b_tokens.clone()),
        ],
        vec![
            make_candidate("b", b_tokens),
            make_candidate("a", a_tokens),
            make_candidate("c", c_tokens),
        ],
    ] {
        let mut progress = NoopSimilarityProgress;
        let (detections, _) = group_candidates(&order, &opts, &mut progress);
        assert_eq!(
            detections.len(),
            1,
            "3-function star cluster {{A, B, C}} must not be dropped regardless of order"
        );
        assert_eq!(detections[0].metrics[0].value, 3);
    }
    Ok(())
}

#[test]
fn alpha_renaming_and_callee_preservation_separate_unrelated_skeletons() -> Result<()> {
    let source = r#"
fn format_user(user: &User) -> String {
    let name = sanitize_name(&user.name);
    let email = normalize_email(&user.email);
    let badge = lookup_badge(&user.tier);
    format_profile(name, email, badge)
}

fn compute_tax(order: &Order) -> Decimal {
    let base = calculate_subtotal(&order.items);
    let rate = lookup_tax_rate(&order.region);
    let credit = resolve_discount(&order.coupon);
    apply_tax_rate(base, rate, credit)
}

fn schedule_job(task: &Task) -> Receipt {
    let queue = select_queue(&task.priority);
    let delay = compute_backoff(&task.retries);
    let lease = acquire_lease(&task.shard);
    enqueue_dispatch(queue, delay, lease)
}
"#;
    let mut strict = options();
    strict.threshold = 0.85;
    let detections = scan_similar_functions(&[SourceFile::new("src/lib.rs", source)], &strict)?;
    assert!(
        detections.is_empty(),
        "unrelated functions calling distinct domain helpers must not score >= 0.85: {detections:#?}"
    );
    Ok(())
}

#[test]
fn python_class_methods_are_classified_as_methods_separately_from_free_functions() -> Result<()> {
    let source = r#"
def free_one(items):
    total = 0
    for item in items:
        if item.score > 10:
            total += item.score * 2
        else:
            total += item.score
    return total

def free_two(records):
    sum_val = 1
    for record in records:
        if record.score > 20:
            sum_val += record.score * 2
        else:
            sum_val += record.score
    return sum_val

class Scorer:
    def method_one(self, rows):
        acc = 2
        for row in rows:
            if row.score > 30:
                acc += row.score * 2
            else:
                acc += row.score
        return acc
"#;
    // 2 free functions + 1 class method => neither bucket reaches min_group_size=3.
    let detections = scan_similar_functions(&[SourceFile::new("src/app.py", source)], &options())?;
    assert!(
        detections.is_empty(),
        "Python class methods must be classified as Method, not merged with free Function bucket: {detections:#?}"
    );
    Ok(())
}

pub(super) fn javascript_three_similar_functions() -> &'static str {
    r#"
function alpha(items) {
  let total = 0;
  for (const item of items) {
    if (item.score > 10) {
      total += item.score * 2;
    } else {
      total += item.score;
    }
  }
  return total;
}

function beta(records) {
  let sum = 1;
  for (const record of records) {
    if (record.score > 20) {
      sum += record.score * 2;
    } else {
      sum += record.score;
    }
  }
  return sum;
}

function gamma(rows) {
  let acc = 2;
  for (const row of rows) {
    if (row.score > 30) {
      acc += row.score * 2;
    } else {
      acc += row.score;
    }
  }
  return acc;
}
"#
}
