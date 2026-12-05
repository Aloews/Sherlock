use serde::{Deserialize, Serialize};

const OUTCOMES: [Outcome; 3] = [Outcome::Home, Outcome::Draw, Outcome::Away];
const LAMBDAS: [f64; 5] = [0.01, 0.1, 1.0, 10.0, 100.0];
const K_FORM_GRID: [f64; 7] = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0];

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
    pub match_date: String,
    pub home_key: String,
    pub away_key: String,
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
    pub own_pick: Outcome,
    pub expected_total_goals: f64,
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
        // Home scoring rate plus away scoring rate; defensive concessions
        // are not themselves expected goals for the respective team.
        let expected_total_goals = row.value(8) + row.value(11);
        Ok(ForecastPrediction {
            llm_pick,
            llm_raw_margin,
            own_pick: own_pick(row, &self.own),
            expected_total_goals,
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
        assert!(prediction.expected_total_goals >= 0.0);
    }

    #[test]
    fn insufficient_or_unsettled_data_does_not_train_a_model() {
        assert!(ForecastModel::fit(&(0..20).map(fixture).collect::<Vec<_>>()).is_err());
        let mut rows: Vec<_> = (0..40).map(fixture).collect();
        rows.iter_mut().for_each(|row| row.outcome = None);
        assert!(ForecastModel::fit(&rows).is_err());
    }
}
