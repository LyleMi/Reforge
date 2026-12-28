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
fn detects_similar_bash_functions() -> Result<()> {
    let source = r#"
alpha() {
  total=0
  for item in "$@"; do
    if [ "$item" -gt 10 ]; then
      total=$((total + item * 2))
    else
      total=$((total + item))
    fi
  done
  echo "$total"
}

beta() {
  sum=1
  for record in "$@"; do
    if [ "$record" -gt 20 ]; then
      sum=$((sum + record * 2))
    else
      sum=$((sum + record))
    fi
  done
  echo "$sum"
}

gamma() {
  acc=2
  for row in "$@"; do
    if [ "$row" -gt 30 ]; then
      acc=$((acc + row * 2))
    else
      acc=$((acc + row))
    fi
  done
  echo "$acc"
}
"#;

    let scan =
        scan_similar_functions_report(&[SourceFile::new("scripts/deploy.sh", source)], &options())?;

    assert_eq!(scan.candidate_count, 3, "{scan:#?}");
    assert_eq!(scan.detections.len(), 1, "{scan:#?}");
    Ok(())
}

#[test]
fn detects_similar_powershell_functions() -> Result<()> {
    let source = r#"
function Invoke-Alpha($Items) {
  $total = 0
  foreach ($item in $Items) {
    if ($item.Score -gt 10) {
      $total += $item.Score * 2
    } else {
      $total += $item.Score
    }
  }
  return $total
}

function Invoke-Beta($Records) {
  $sum = 1
  foreach ($record in $Records) {
    if ($record.Score -gt 20) {
      $sum += $record.Score * 2
    } else {
      $sum += $record.Score
    }
  }
  return $sum
}

function Invoke-Gamma($Rows) {
  $acc = 2
  foreach ($row in $Rows) {
    if ($row.Score -gt 30) {
      $acc += $row.Score * 2
    } else {
      $acc += $row.Score
    }
  }
  return $acc
}
"#;

    let scan = scan_similar_functions_report(
        &[SourceFile::new("scripts/deploy.ps1", source)],
        &options(),
    )?;

    assert_eq!(scan.candidate_count, 3, "{scan:#?}");
    assert_eq!(scan.detections.len(), 1, "{scan:#?}");
    Ok(())
}

#[test]
fn detects_similar_lean_functions() -> Result<()> {
    let source = r#"def scoreAlpha (items : List Nat) (offset : Nat) : Nat :=
  match items with
  | [] => offset
  | head :: tail =>
    if head > offset then
      let adjusted := head + offset + 1
      adjusted + tail.length
    else
      offset + tail.length

def scoreBeta (values : List Nat) (bias : Nat) : Nat :=
  match values with
  | [] => bias
  | first :: rest =>
    if first > bias then
      let shifted := first + bias + 1
      shifted + rest.length
    else
      bias + rest.length
"#;
    let scan = scan_similar_functions_report(
        &[SourceFile::new("MyPkg/Score.lean", source)],
        &SimilarFunctionOptions {
            min_tokens: 10,
            min_group_size: 2,
            threshold: 0.85,
            include_test_similarity: false,
        },
    )?;
    assert_eq!(scan.candidate_count, 2, "{scan:#?}");
    assert_eq!(scan.detections.len(), 1, "{scan:#?}");

    let distinct = r#"def runAlpha (x : Nat) (y : Nat) : Id Nat := do
  let a := parseHeader x y
  let b := validateChecksum a x
  let c := normalizePayload b y
  return (commitRecord c)

def runBeta (p : Nat) (q : Nat) : Id Nat := do
  let a := renderFooter p q
  let b := formatTimestamp a p
  let c := compressStream b q
  return (flushBuffer c)
"#;
    let distinct_scan = scan_similar_functions_report(
        &[SourceFile::new("MyPkg/Distinct.lean", distinct)],
        &SimilarFunctionOptions {
            min_tokens: 10,
            min_group_size: 2,
            threshold: 0.85,
            include_test_similarity: false,
        },
    )?;
    assert!(
        distinct_scan.detections.is_empty(),
        "Lean functions with distinct callees must not be flagged as duplicates: {distinct_scan:#?}"
    );
    Ok(())
}
