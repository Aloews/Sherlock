use serde::{Deserialize, Serialize};

const OUTCOMES: [Outcome; 3] = [Outcome::Home, Outcome::Draw, Outcome::Away];
const LAMBDAS: [f64; 5] = [0.01, 0.1, 1.0, 10.0, 100.0];
const K_FORM_GRID: [f64; 6] = [0.0, 0.5, 1.0, 1.5, 2.0, 3.0];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum Outcome {
    #[serde(rename = "H")]
    Home,
    #[serde(rename = "D")]
    Draw,
    #[serde(rename = "A")]
    Away,
}

impl Outcome {
    fn index(self) -> usize {
        match self { Self::Home => 0, Self::Draw => 1, Self::Away => 2 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastInput {
    #[serde(alias = "commence_at")]
    pub match_date: String,
    pub home_key: String,
    pub away_key: String,
    #[serde(default)]
    pub outcome: Option<Outcome>,
    pub h_gf: Option<f64>,
    pub h_ga: Option<f64>,
    pub a_gf: Option<f64>,
    pub a_ga: Option<f64>,
    pub h_wr: Option<f64>,
    pub a_wr: Option<f64>,
    pub h_dr: Option<f64>,
    pub a_dr: Option<f64>,
    pub h_home_gf: Option<f64>,
    pub h_home_ga: Option<f64>,
    pub h_home_wr: Option<f64>,
    pub a_away_gf: Option<f64>,
    pub a_away_ga: Option<f64>,
    pub a_away_wr: Option<f64>,
}

impl ForecastInput {
    fn value(&self, field: usize) -> f64 {
        let values = [
            self.h_gf, self.h_ga, self.a_gf, self.a_ga, self.h_wr, self.a_wr,
            self.h_dr, self.a_dr, self.h_home_gf, self.h_home_ga,
            self.h_home_wr, self.a_away_gf, self.a_away_ga, self.a_away_wr,
        ];
        values[field].unwrap_or(0.0)
    }

    fn design_row(&self) -> Vec<f64> {
        let mut row = vec![1.0];
        row.extend((0..14).map(|i| self.value(i)));
        row.push(expected_goal_difference(self));
        row
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OwnModelParameters {
    pub tau_home: f64,
    pub tau_away: f64,
    pub k_form: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastModel {
    /// 16 features x 3 outcomes, trained with one-vs-rest ridge regression.
    pub weights: Vec<Vec<f64>>,
    pub lambda: f64,
    pub own: OwnModelParameters,
    pub trained_on: usize,
    pub trained_through: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastPrediction {
    pub llm_pick: Outcome,
    /// Relative score margin, deliberately not labelled as a probability.
    pub llm_raw_margin: f64,
    /// Legacy-compatible, uncalibrated confidence score in 0..=1.
    /// This is not a probability until Platt calibration has been evaluated.
    pub llm_raw_confidence: f64,
    pub own_pick: Outcome,
    /// Legacy-compatible, uncalibrated confidence score in 0..=1.
    pub own_raw_confidence: f64,
    pub llm_expected_total_goals: f64,
    pub own_expected_total_goals: f64,
    /// Backward-compatible alias of the linear model's expected total.
    pub expected_total_goals: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlattCalibration {
    pub a: f64,
    pub b: f64,
    pub trained_on: usize,
    pub tested_on: usize,
    pub brier_raw: f64,
    pub brier_cal: f64,
    pub brier_const: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationSample {
    pub confidence: f64,
    pub correct: bool,
}

const CALIBRATION_EPSILON: f64 = 1e-4;

fn clamp_probability(value: f64) -> f64 {
    value.clamp(CALIBRATION_EPSILON, 1.0 - CALIBRATION_EPSILON)
}

fn logit(value: f64) -> f64 {
    let p = clamp_probability(value);
    (p / (1.0 - p)).ln()
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}

fn brier_score(samples: &[CalibrationSample], predictions: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().zip(predictions)
        .map(|(sample, prediction)| {
            let actual = if sample.correct { 1.0 } else { 0.0 };
            (prediction - actual).powi(2)
        })
        .sum::<f64>() / samples.len() as f64
}

fn calibration_loss(xs: &[f64], targets: &[f64], a: f64, b: f64) -> f64 {
    xs.iter().zip(targets).map(|(x, target)| {
        let p = clamp_probability(sigmoid(a * x + b));
        -(target * p.ln() + (1.0 - target) * (1.0 - p).ln())
    }).sum::<f64>() / xs.len() as f64
}

/// Fit Platt scaling chronologically: first 70% trains, last 30% is untouched.
/// Uses the same smoothed targets, Newton steps and constant baseline as the
/// legacy calibration worker. Fewer than 40 labelled forecasts are rejected.
pub fn fit_platt(samples: &[CalibrationSample]) -> Result<PlattCalibration, String> {
    if samples.len() < 40 {
        return Err(format!("at least 40 graded forecasts are required for calibration; got {}", samples.len()));
    }
    if samples.iter().any(|sample| {
        !sample.confidence.is_finite() || !(0.0..=1.0).contains(&sample.confidence)
    }) {
        return Err("calibration confidence must be finite and between 0 and 1".into());
    }
    let split = ((samples.len() as f64) * 0.7).floor() as usize;
    let split = split.max(1).min(samples.len() - 1);
    let train = &samples[..split];
    let test = &samples[split..];
    let positives = train.iter().filter(|sample| sample.correct).count();
    let negatives = train.len() - positives;
    let high_target = (positives as f64 + 1.0) / (positives as f64 + 2.0);
    let low_target = 1.0 / (negatives as f64 + 2.0);
    let xs: Vec<f64> = train.iter().map(|sample| logit(sample.confidence)).collect();
    let targets: Vec<f64> = train.iter().map(|sample| {
        if sample.correct { high_target } else { low_target }
    }).collect();
    let mean_x = xs.iter().sum::<f64>() / xs.len() as f64;
    let variance = xs.iter().map(|x| (x - mean_x).powi(2)).sum::<f64>() / xs.len() as f64;
    let mean_target = targets.iter().sum::<f64>() / targets.len() as f64;

    let (a, b) = if variance < 1e-12 {
        (0.0, logit(mean_target))
    } else {
        let mut a = 1.0;
        let mut b = 0.0;
        let mut loss = calibration_loss(&xs, &targets, a, b);
        for _ in 0..50 {
            let mut gradient_a = 0.0;
            let mut gradient_b = 0.0;
            let mut hessian_aa = 1e-6;
            let mut hessian_ab = 0.0;
            let mut hessian_bb = 1e-6;
            for (x, target) in xs.iter().zip(&targets) {
                let p = sigmoid(a * x + b);
                let d = p - target;
                let weight = (p * (1.0 - p)).max(1e-12);
                gradient_a += d * x;
                gradient_b += d;
                hessian_aa += weight * x * x;
                hessian_ab += weight * x;
                hessian_bb += weight;
            }
            let determinant = hessian_aa * hessian_bb - hessian_ab * hessian_ab;
            if determinant.abs() < 1e-18 {
                break;
            }
            let step_a = (hessian_bb * gradient_a - hessian_ab * gradient_b) / determinant;
            let step_b = (hessian_aa * gradient_b - hessian_ab * gradient_a) / determinant;
            let mut scale = 1.0;
            let mut next = None;
            for _ in 0..20 {
                let next_a = a - scale * step_a;
                let next_b = b - scale * step_b;
                let next_loss = calibration_loss(&xs, &targets, next_a, next_b);
                if next_loss <= loss {
                    next = Some((next_a, next_b, next_loss));
                    break;
                }
                scale /= 2.0;
            }
            let Some((next_a, next_b, next_loss)) = next else { break };
            let moved = (scale * step_a).abs() + (scale * step_b).abs();
            a = next_a;
            b = next_b;
            loss = next_loss;
            if moved < 1e-10 {
                break;
            }
        }
        (a, b)
    };

    let test_raw: Vec<f64> = test.iter().map(|sample| sample.confidence).collect();
    let test_calibrated: Vec<f64> = test.iter().map(|sample| sigmoid(a * logit(sample.confidence) + b)).collect();
    let constant = train.iter().filter(|sample| sample.correct).count() as f64 / train.len() as f64;
    let test_constant = vec![constant; test.len()];
    Ok(PlattCalibration {
        a,
        b,
        trained_on: train.len(),
        tested_on: test.len(),
        brier_raw: brier_score(test, &test_raw),
        brier_cal: brier_score(test, &test_calibrated),
        brier_const: brier_score(test, &test_constant),
    })
}

pub fn apply_platt(calibration: &PlattCalibration, raw: f64) -> Result<f64, String> {
    if !raw.is_finite() || !(0.0..=1.0).contains(&raw) {
        return Err("raw confidence must be finite and between 0 and 1".into());
    }
    Ok(sigmoid(calibration.a * logit(raw) + calibration.b))
}


#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastMetrics {
    pub accuracy: f64,
    pub samples: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastFitReport {
    pub train_matches: usize,
    pub validation_matches: usize,
    pub test_matches: usize,
    pub chosen_lambda: f64,
    pub validation_accuracy: f64,
    pub llm_test: ForecastMetrics,
    pub own_test: ForecastMetrics,
    pub baseline_test: ForecastMetrics,
    pub baseline_outcome: Outcome,
    pub test_start: String,
    pub test_end: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForecastFit {
    pub model: ForecastModel,
    pub report: ForecastFitReport,
}

fn expected_goal_difference(row: &ForecastInput) -> f64 {
    let home = (row.value(0) + row.value(3)) / 2.0;
    let away = (row.value(2) + row.value(1)) / 2.0;
    home - away
}

fn venue_difference(row: &ForecastInput) -> f64 {
    let home = (row.value(8) + row.value(12)) / 2.0;
    let away = (row.value(11) + row.value(9)) / 2.0;
    home - away
}

fn venue_form(row: &ForecastInput) -> f64 {
    row.value(10) - row.value(13)
}

fn own_pick(row: &ForecastInput, params: &OwnModelParameters) -> Outcome {
    let signal = venue_difference(row) + params.k_form * venue_form(row);
    let drawish = (row.value(6) + row.value(7)) / 2.0;
    if signal > params.tau_home * (1.0 + drawish) {
        Outcome::Home
    } else if signal < -params.tau_away * (1.0 + drawish) {
        Outcome::Away
    } else {
        Outcome::Draw
    }
}

fn linear_solve(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Result<Vec<f64>, String> {
    let n = rhs.len();
    if matrix.len() != n || matrix.iter().any(|row| row.len() != n) {
        return Err("invalid ridge matrix shape".into());
    }
    for column in 0..n {
        let pivot = (column..n).max_by(|a, b| {
            matrix[*a][column].abs().total_cmp(&matrix[*b][column].abs())
        }).ok_or_else(|| "empty ridge pivot range".to_owned())?;
        if matrix[pivot][column].abs() < 1e-12 {
            return Err("ridge system is singular".into());
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);

        let divisor = matrix[column][column];
        for value in matrix[column].iter_mut().skip(column) {
            *value /= divisor;
        }
        rhs[column] /= divisor;

        for row in 0..n {
            if row == column { continue; }
            let factor = matrix[row][column];
            if factor == 0.0 { continue; }
            for j in column..n {
                matrix[row][j] -= factor * matrix[column][j];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    Ok(rhs)
}

fn fit_ridge(rows: &[ForecastInput], lambda: f64) -> Result<Vec<Vec<f64>>, String> {
    const FEATURES: usize = 16;
    let mut gram = vec![vec![0.0; FEATURES]; FEATURES];
    let mut targets = vec![vec![0.0; 3]; FEATURES];
    for row in rows {
        let outcome = row.outcome.ok_or_else(|| "training row has no settled outcome".to_owned())?;
        let x = row.design_row();
        for i in 0..FEATURES {
            for j in 0..FEATURES { gram[i][j] += x[i] * x[j]; }
            targets[i][outcome.index()] += x[i];
        }
    }
    for (i, row) in gram.iter_mut().enumerate().skip(1) {
        row[i] += lambda;
    } // do not penalize intercept
    let mut weights = vec![vec![0.0; 3]; FEATURES];
    for class in 0..3 {
        let rhs = targets.iter().map(|row| row[class]).collect();
        let solution = linear_solve(gram.clone(), rhs)?;
        for (i, coefficient) in solution.into_iter().enumerate() {
            weights[i][class] = coefficient;
        }
    }
    Ok(weights)
}

fn linear_prediction(weights: &[Vec<f64>], row: &ForecastInput) -> (Outcome, f64) {
    let x = row.design_row();
    let mut scores = [0.0; 3];
    for i in 0..x.len() {
        for class in 0..3 { scores[class] += x[i] * weights[i][class]; }
    }
    let mut order = [0usize, 1, 2];
    order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]));
    let margin = scores[order[0]] - scores[order[1]];
    (OUTCOMES[order[0]], margin)
}

fn accuracy(rows: &[ForecastInput], predictions: &[Outcome]) -> f64 {
    if rows.is_empty() { return 0.0; }
    let correct = rows.iter().zip(predictions).filter(|(row, prediction)| row.outcome == Some(**prediction)).count();
    correct as f64 / rows.len() as f64
}

fn fit_own(rows: &[ForecastInput]) -> OwnModelParameters {
    let mut best_hits = -1_i64;
    let mut best = OwnModelParameters { tau_home: 0.2, tau_away: 0.2, k_form: 0.0 };
    for k_form in K_FORM_GRID {
        for h in 0..=20 {
            for a in 0..=20 {
                let candidate = OwnModelParameters {
                    tau_home: h as f64 * 0.05,
                    tau_away: a as f64 * 0.05,
                    k_form,
                };
                let hits = rows.iter().filter(|row| {
                    row.outcome == Some(own_pick(row, &candidate))
                }).count() as i64;
                if hits > best_hits {
                    best_hits = hits;
                    best = candidate;
                }
            }
        }
    }
    best
}

impl ForecastModel {
    pub fn fit(inputs: &[ForecastInput]) -> Result<ForecastFit, String> {
        let mut rows: Vec<ForecastInput> = inputs.iter().filter(|r| r.outcome.is_some()).cloned().collect();
        rows.sort_by(|a, b| (&a.match_date, &a.home_key, &a.away_key).cmp(&(&b.match_date, &b.home_key, &b.away_key)));
        if rows.len() < 30 {
            return Err(format!("at least 30 settled, chronologically ordered matches are required; got {}", rows.len()));
        }
        let n = rows.len();
        let train_end = ((n as f64) * 0.60).floor() as usize;
        let valid_end = ((n as f64) * 0.80).floor() as usize;
        let train_end = train_end.max(1).min(n - 2);
        let valid_end = valid_end.max(train_end + 1).min(n - 1);
        let train = &rows[..train_end];
        let validation = &rows[train_end..valid_end];
        let test = &rows[valid_end..];

        let mut best: Option<(f64, f64, Vec<Vec<f64>>)> = None;
        for lambda in LAMBDAS {
            let weights = fit_ridge(train, lambda)?;
            let predictions: Vec<Outcome> = validation.iter()
                .map(|row| linear_prediction(&weights, row).0).collect();
            let score = accuracy(validation, &predictions);
            if best.as_ref().map(|(old, _, _)| score > *old).unwrap_or(true) {
                best = Some((score, lambda, weights));
            }
        }
        let (validation_accuracy, lambda, weights) = best.ok_or_else(|| "no ridge candidate fitted".to_owned())?;
        let own = fit_own(validation);
        let llm_predictions: Vec<Outcome> = test.iter().map(|row| linear_prediction(&weights, row).0).collect();
        let own_predictions: Vec<Outcome> = test.iter().map(|row| own_pick(row, &own)).collect();

        let mut counts = [0usize; 3];
        for row in train {
            if let Some(outcome) = row.outcome { counts[outcome.index()] += 1; }
        }
        let baseline = OUTCOMES.iter().copied().max_by_key(|outcome| counts[outcome.index()]).unwrap_or(Outcome::Draw);
        let baseline_predictions = vec![baseline; test.len()];
        let model = ForecastModel {
            weights,
            lambda,
            own: own.clone(),
            trained_on: train.len(),
            trained_through: train.last().map(|r| r.match_date.clone()).unwrap_or_default(),
        };
        let report = ForecastFitReport {
            train_matches: train.len(),
            validation_matches: validation.len(),
            test_matches: test.len(),
            chosen_lambda: lambda,
            validation_accuracy,
            llm_test: ForecastMetrics { accuracy: accuracy(test, &llm_predictions), samples: test.len() },
            own_test: ForecastMetrics { accuracy: accuracy(test, &own_predictions), samples: test.len() },
            baseline_test: ForecastMetrics { accuracy: accuracy(test, &baseline_predictions), samples: test.len() },
            baseline_outcome: baseline,
            test_start: test.first().map(|r| r.match_date.clone()).unwrap_or_default(),
            test_end: test.last().map(|r| r.match_date.clone()).unwrap_or_default(),
        };
        Ok(ForecastFit { model, report })
    }

    pub fn predict(&self, row: &ForecastInput) -> Result<ForecastPrediction, String> {
        if self.weights.len() != 16 || self.weights.iter().any(|r| r.len() != 3) {
            return Err("forecast model weights have an invalid shape".into());
        }
        let (llm_pick, llm_raw_margin) = linear_prediction(&self.weights, row);
        let llm_raw_confidence = (llm_raw_margin / 0.25).clamp(0.0, 1.0);
        let signal = venue_difference(row) + self.own.k_form * venue_form(row);
        let drawish = (row.value(6) + row.value(7)) / 2.0;
        let threshold = if signal > 0.0 { self.own.tau_home } else { self.own.tau_away };
        let own_edge = signal.abs() - threshold * (1.0 + drawish);
        let own_raw_confidence = (own_edge.abs() / 0.6).clamp(0.0, 1.0);
        // Keep the two legacy expected-goals calculations separate. The
        // linear model uses overall form; the interpretable model uses home
        // scoring and away concessions from the venue-specific window.
        let llm_expected_total_goals = (
            row.value(0) + row.value(3) + row.value(2) + row.value(1)
        ) / 2.0;
        let own_expected_total_goals = (
            row.value(8) + row.value(12) + row.value(11) + row.value(9)
        ) / 2.0;
        Ok(ForecastPrediction {
            llm_pick,
            llm_raw_margin,
            llm_raw_confidence,
            own_pick: own_pick(row, &self.own),
            own_raw_confidence,
            llm_expected_total_goals,
            own_expected_total_goals,
            expected_total_goals: llm_expected_total_goals,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(index: usize) -> ForecastInput {
        let strong_home = index % 4 != 0;
        ForecastInput {
            match_date: format!("2026-{:02}-{:02}", index / 28 + 1, index % 28 + 1),
            home_key: format!("home-{index}"),
            away_key: format!("away-{index}"),
            outcome: Some(if strong_home { Outcome::Home } else { Outcome::Away }),
            h_gf: Some(if strong_home { 2.1 } else { 0.8 }),
            h_ga: Some(0.9),
            a_gf: Some(0.8),
            a_ga: Some(if strong_home { 1.8 } else { 0.7 }),
            h_wr: Some(if strong_home { 0.65 } else { 0.25 }),
            a_wr: Some(0.30),
            h_dr: Some(0.20),
            a_dr: Some(0.25),
            h_home_gf: Some(if strong_home { 2.3 } else { 0.7 }),
            h_home_ga: Some(0.8),
            h_home_wr: Some(if strong_home { 0.70 } else { 0.20 }),
            a_away_gf: Some(0.7),
            a_away_ga: Some(1.9),
            a_away_wr: Some(0.20),
        }
    }

    #[test]
    fn fit_uses_chronological_train_validation_test_windows() {
        let rows: Vec<_> = (0..100).map(fixture).collect();
        let fit = ForecastModel::fit(&rows).unwrap();
        assert_eq!(fit.report.train_matches, 60);
        assert_eq!(fit.report.validation_matches, 20);
        assert_eq!(fit.report.test_matches, 20);
        assert_eq!(fit.model.trained_through, rows[59].match_date);
        assert_eq!(fit.report.test_start, rows[80].match_date);
    }

    #[test]
    fn model_prediction_is_not_mislabeled_as_probability() {
        let rows: Vec<_> = (0..100).map(fixture).collect();
        let fit = ForecastModel::fit(&rows).unwrap();
        let prediction = fit.model.predict(&fixture(101)).unwrap();
        assert!(prediction.llm_raw_margin.is_finite());
        assert!((0.0..=1.0).contains(&prediction.llm_raw_confidence));
        assert!((0.0..=1.0).contains(&prediction.own_raw_confidence));
        assert!(prediction.expected_total_goals >= 0.0);
        assert!(prediction.llm_expected_total_goals >= 0.0);
        assert!(prediction.own_expected_total_goals >= 0.0);
    }


    #[test]
    fn platt_calibration_is_chronological_and_constant_scores_are_stable() {
        let samples: Vec<_> = (0..100).map(|index| CalibrationSample {
            confidence: 0.7,
            correct: index % 3 != 0,
        }).collect();
        let fitted = fit_platt(&samples).unwrap();
        assert_eq!(fitted.trained_on, 70);
        assert_eq!(fitted.tested_on, 30);
        assert!(fitted.a.abs() < 1e-12);
        let calibrated = apply_platt(&fitted, 0.7).unwrap();
        assert!((0.0..=1.0).contains(&calibrated));
        assert!(fitted.brier_raw.is_finite());
        assert!(fitted.brier_cal.is_finite());
        assert!(fitted.brier_const.is_finite());
    }

    #[test]
    fn platt_rejects_small_or_invalid_samples() {
        let small: Vec<_> = (0..39).map(|_| CalibrationSample { confidence: 0.5, correct: true }).collect();
        assert!(fit_platt(&small).is_err());
        let invalid: Vec<_> = (0..40).map(|_| CalibrationSample { confidence: 1.5, correct: false }).collect();
        assert!(fit_platt(&invalid).is_err());
    }

    #[test]
    fn insufficient_or_unsettled_data_does_not_train_a_model() {
        assert!(ForecastModel::fit(&(0..20).map(fixture).collect::<Vec<_>>()).is_err());
        let mut rows: Vec<_> = (0..40).map(fixture).collect();
        rows.iter_mut().for_each(|row| row.outcome = None);
        assert!(ForecastModel::fit(&rows).is_err());
    }
}
