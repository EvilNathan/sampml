//! sampml (YashasSamaga, MIT, repo terarsip) ditulis ulang Rust
//! (Fase 8), clean-room dari README publik (`README.md`,
//! `sampml/README.md`, `examples/anti-aimbot/README.md`) +
//! `aimbot_dc.inc`. Source asli tidak dibaca.
//!
//! Permukaan yang terpublikasi di dokumentasi itu:
//! - Library ML: `feature_vector` (array fitur), `data::reader`
//!   (dataset teks, satu vektor per baris), `data::write`, dan
//!   `trainer::svm_classifier` — SVM kernel RBF yang menormalisasi
//!   data dan memilih gamma/C lewat cross-validation;
//!   `set_samples(positif, negatif)`, `train()`, `serialize(file)`,
//!   `deserialize(file)`, `test(vektor)` = probabilitas positif.
//! - Contoh anti-aimbot: `aimbot_dc.inc` (enum `E_SHOT_VECTOR` +
//!   stock `EncodeShotVector`/`CollectDataOPWS`, disertakan di
//!   `pawn/`) — **tanpa native/forward sama sekali** di `.inc`.
//!
//! Jadi ledger `.inc` = 0 native/0 forward, dan nama native plugin
//! deteksi asli tidak terpublikasi di `.inc`/README (BELUM — tidak
//! dikarang seolah kompatibel). Port Rust ini mengimplementasikan
//! library ML-nya persis permukaan README (SVM RBF SMO +
//! normalisasi + CV gamma/C + dataset teks + serialize) dan
//! mengeksposnya ke Pawn lewat native baru berawalan `SampML_`
//! (permukaan Rust-port, terdokumentasi di `pawn/sampml.inc`).
//! Format serialize adalah format teks port ini — file model dlib
//! asli (`svm_classifier.dat` hasil training lama) BELUM bisa
//! dibaca; model dilatih ulang dari dataset teks yang sama
//! (`data::reader` formatnya sama: satu vektor per baris).
//!
//! Path file native dibatasi relatif di bawah `scriptfiles/`
//! (tanpa `..`/absolut), pola sama plugin-filemanager.

use samp_plugin_sdk::{export_plugin, Host, NativeCall, Plugin};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Native `.inc` asli: tidak ada (aimbot_dc.inc murni stock Pawn).
pub const ORIGINAL_NATIVES: &[(&str, &str)] = &[];
/// Forward `.inc` asli: tidak ada.
pub const ORIGINAL_FORWARDS: &[(&str, &str)] = &[];

/// Native permukaan Rust-port (baru, bukan klaim kompatibel asli).
pub const NATIVES: &[(&str, &str)] = &[
    ("SampML_CreateClassifier", ""),
    ("SampML_DestroyClassifier", "i"),
    ("SampML_AddSample", "iiai"),
    ("SampML_LoadDataset", "iis"),
    ("SampML_SampleCount", "ii"),
    ("SampML_Train", "i"),
    ("SampML_Test", "iai"),
    ("SampML_Serialize", "is"),
    ("SampML_Deserialize", "is"),
];

// ---------------------------------------------------------------------------
// Feature vector + dataset teks (data::reader / data::write)
// ---------------------------------------------------------------------------

/// `sampml::feature_vector` — array fitur f64.
pub type FeatureVector = Vec<f64>;

/// Parse dataset teks: satu vektor per baris, fitur dipisah spasi.
/// Baris kosong dilewati; baris rusak / panjang tak konsisten =
/// `Err` (nomor baris disebut).
pub fn parse_dataset(text: &str) -> Result<Vec<FeatureVector>, String> {
    let mut out: Vec<FeatureVector> = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut vec = Vec::new();
        for tok in line.split_whitespace() {
            vec.push(
                tok.parse::<f64>()
                    .map_err(|_| format!("dataset baris {}: '{tok}' bukan angka", lineno + 1))?,
            );
        }
        if let Some(first) = out.first() {
            if vec.len() != first.len() {
                return Err(format!(
                    "dataset baris {}: {} fitur, diharapkan {}",
                    lineno + 1,
                    vec.len(),
                    first.len()
                ));
            }
        }
        out.push(vec);
    }
    Ok(out)
}

/// `sampml::data::write` — tulis dataset format yang sama.
pub fn format_dataset(samples: &[FeatureVector]) -> String {
    let mut out = String::new();
    for v in samples {
        let parts: Vec<String> = v.iter().map(|x| format!("{x:.6}")).collect();
        out.push_str(&parts.join(" "));
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// SVM RBF (svm_classifier): normalisasi + CV gamma/C + SMO
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct SvmClassifier {
    positive: Vec<FeatureVector>,
    negative: Vec<FeatureVector>,
    // Model terlatih:
    mean: Vec<f64>,
    std_dev: Vec<f64>,
    gamma: f64,
    bias: f64,
    /// (alpha * y, vektor ternormalisasi) support vector.
    support: Vec<(f64, FeatureVector)>,
    /// Kalibrasi Platt: P(positif) = 1/(1+exp(a*keputusan+b)).
    platt_a: f64,
    platt_b: f64,
    trained: bool,
}

fn rbf(a: &[f64], b: &[f64], gamma: f64) -> f64 {
    let dist: f64 = a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum();
    (-gamma * dist).exp()
}

impl SvmClassifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// `set_samples(positif, negatif)` versi akumulatif per label
    /// (1 = positif, 0 = negatif). Panjang fitur harus konsisten.
    pub fn add_sample(&mut self, positive: bool, features: FeatureVector) -> Result<(), String> {
        if features.is_empty() || features.iter().any(|x| !x.is_finite()) {
            return Err("fitur kosong / tidak finite".into());
        }
        if let Some(first) = self.positive.first().or_else(|| self.negative.first()) {
            if features.len() != first.len() {
                return Err(format!(
                    "{} fitur, diharapkan {}",
                    features.len(),
                    first.len()
                ));
            }
        }
        if positive {
            self.positive.push(features);
        } else {
            self.negative.push(features);
        }
        self.trained = false;
        Ok(())
    }

    pub fn sample_count(&self, positive: bool) -> usize {
        if positive {
            self.positive.len()
        } else {
            self.negative.len()
        }
    }

    fn feature_len(&self) -> Option<usize> {
        self.positive
            .first()
            .or_else(|| self.negative.first())
            .map(|v| v.len())
    }

    /// `train()`: normalisasi (mean/std per fitur), pilih gamma/C
    /// dengan cross-validation 3-fold deterministik (grid kecil),
    /// lalu latih SVM RBF final dengan SMO.
    pub fn train(&mut self) -> Result<(), String> {
        if self.positive.is_empty() || self.negative.is_empty() {
            return Err("butuh sampel positif DAN negatif".into());
        }
        let nfeat = self.feature_len().unwrap();
        let all: Vec<&FeatureVector> = self.positive.iter().chain(&self.negative).collect();
        self.mean = (0..nfeat)
            .map(|j| all.iter().map(|v| v[j]).sum::<f64>() / all.len() as f64)
            .collect();
        self.std_dev = (0..nfeat)
            .map(|j| {
                let var = all
                    .iter()
                    .map(|v| (v[j] - self.mean[j]).powi(2))
                    .sum::<f64>()
                    / all.len() as f64;
                let sd = var.sqrt();
                if sd < 1e-12 { 1.0 } else { sd }
            })
            .collect();
        let norm = |v: &FeatureVector| -> FeatureVector {
            v.iter()
                .enumerate()
                .map(|(j, x)| (x - self.mean[j]) / self.std_dev[j])
                .collect()
        };
        let xs: Vec<FeatureVector> = all.iter().map(|v| norm(v)).collect();
        let ys: Vec<f64> = (0..self.positive.len())
            .map(|_| 1.0)
            .chain((0..self.negative.len()).map(|_| -1.0))
            .collect();

        // Cross-validation gamma/C (README: otomatis). Grid kecil,
        // fold deterministik indeks % 3; dataset kecil -> default.
        let base_gamma = 1.0 / nfeat as f64;
        let mut best = (f64::NEG_INFINITY, base_gamma, 1.0f64);
        if xs.len() >= 6 {
            for gamma in [base_gamma * 0.5, base_gamma, base_gamma * 2.0] {
                for c in [1.0f64, 10.0] {
                    let mut correct = 0usize;
                    for fold in 0..3 {
                        let train_idx: Vec<usize> =
                            (0..xs.len()).filter(|i| i % 3 != fold).collect();
                        let test_idx: Vec<usize> =
                            (0..xs.len()).filter(|i| i % 3 == fold).collect();
                        if train_idx.iter().all(|&i| ys[i] > 0.0)
                            || train_idx.iter().all(|&i| ys[i] < 0.0)
                        {
                            continue;
                        }
                        let (alphas, bias) = smo(&xs, &ys, &train_idx, gamma, c);
                        for &i in &test_idx {
                            let d = decision(&xs, &ys, &train_idx, &alphas, bias, gamma, &xs[i]);
                            if (d >= 0.0) == (ys[i] > 0.0) {
                                correct += 1;
                            }
                        }
                    }
                    let acc = correct as f64 / xs.len() as f64;
                    if acc > best.0 {
                        best = (acc, gamma, c);
                    }
                }
            }
        }
        let (_, gamma, c) = best;
        let idx: Vec<usize> = (0..xs.len()).collect();
        let (alphas, bias) = smo(&xs, &ys, &idx, gamma, c);
        self.gamma = gamma;
        self.bias = bias;
        self.support = idx
            .iter()
            .filter(|&&i| alphas[i] > 1e-8)
            .map(|&i| (alphas[i] * ys[i], xs[i].clone()))
            .collect();
        // Kalibrasi Platt atas keputusan data latih agar test()
        // benar-benar probabilitas, bukan sigmoid keputusan mentah.
        let decisions: Vec<f64> = idx
            .iter()
            .map(|&i| decision(&xs, &ys, &idx, &alphas, bias, gamma, &xs[i]))
            .collect();
        let (a, b) = platt_fit(&decisions, &ys);
        self.platt_a = a;
        self.platt_b = b;
        self.trained = true;
        Ok(())
    }

    /// `test(vektor)` = probabilitas positif 0..1 (sigmoid keputusan
    /// SVM). Belum terlatih / panjang fitur salah = `None`.
    pub fn test(&self, features: &[f64]) -> Option<f64> {
        if !self.trained || features.len() != self.mean.len() {
            return None;
        }
        let x: FeatureVector = features
            .iter()
            .enumerate()
            .map(|(j, v)| (v - self.mean[j]) / self.std_dev[j])
            .collect();
        let d: f64 = self
            .support
            .iter()
            .map(|(coef, sv)| coef * rbf(sv, &x, self.gamma))
            .sum::<f64>()
            + self.bias;
        Some(1.0 / (1.0 + (self.platt_a * d + self.platt_b).exp()))
    }

    pub fn is_trained(&self) -> bool {
        self.trained
    }

    /// `serialize` format teks port ini (bukan format dlib asli).
    pub fn serialize(&self) -> Result<String, String> {
        if !self.trained {
            return Err("classifier belum terlatih".into());
        }
        let mut out = String::from("SAMPML-RUST-1\n");
        out.push_str(&format!("features {}\n", self.mean.len()));
        out.push_str(&format!("gamma {:.10}\n", self.gamma));
        out.push_str(&format!("bias {:.10}\n", self.bias));
        out.push_str(&format!("platt {:.10} {:.10}\n", self.platt_a, self.platt_b));
        out.push_str(&format!(
            "mean {}\n",
            self.mean.iter().map(|x| format!("{x:.10}")).collect::<Vec<_>>().join(" ")
        ));
        out.push_str(&format!(
            "std {}\n",
            self.std_dev.iter().map(|x| format!("{x:.10}")).collect::<Vec<_>>().join(" ")
        ));
        out.push_str(&format!("support {}\n", self.support.len()));
        for (coef, sv) in &self.support {
            out.push_str(&format!(
                "{coef:.10} {}\n",
                sv.iter().map(|x| format!("{x:.10}")).collect::<Vec<_>>().join(" ")
            ));
        }
        Ok(out)
    }

    /// `deserialize` format teks port ini.
    pub fn deserialize(&mut self, text: &str) -> Result<(), String> {
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some("SAMPML-RUST-1") {
            return Err("bukan file model sampml-rust (model dlib asli BELUM didukung)".into());
        }
        let mut nfeat = 0usize;
        let (mut gamma, mut bias) = (0.0f64, 0.0f64);
        let (mut platt_a, mut platt_b) = (-1.0f64, 0.0f64);
        let (mut mean, mut std_dev) = (Vec::new(), Vec::new());
        let mut support = Vec::new();
        for line in lines {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            let nums = |s: &str| -> Result<Vec<f64>, String> {
                s.split_whitespace()
                    .map(|t| t.parse::<f64>().map_err(|_| format!("angka rusak: {t}")))
                    .collect()
            };
            match key {
                "features" => nfeat = rest.trim().parse().map_err(|_| "features rusak")?,
                "gamma" => gamma = rest.trim().parse().map_err(|_| "gamma rusak")?,
                "bias" => bias = rest.trim().parse().map_err(|_| "bias rusak")?,
                "mean" => mean = nums(rest)?,
                "std" => std_dev = nums(rest)?,
                "platt" => {
                    let v = nums(rest)?;
                    if v.len() == 2 {
                        platt_a = v[0];
                        platt_b = v[1];
                    }
                }
                "support" => {}
                _ => {
                    let row = nums(line)?;
                    if row.len() != nfeat + 1 {
                        return Err("baris support vector panjang salah".into());
                    }
                    support.push((row[0], row[1..].to_vec()));
                }
            }
        }
        if nfeat == 0 || mean.len() != nfeat || std_dev.len() != nfeat || support.is_empty() {
            return Err("file model tidak lengkap".into());
        }
        self.mean = mean;
        self.std_dev = std_dev;
        self.gamma = gamma;
        self.bias = bias;
        self.support = support;
        self.platt_a = platt_a;
        self.platt_b = platt_b;
        self.trained = true;
        Ok(())
    }
}

/// Fit Platt scaling (regresi logistik 1D atas keputusan SVM,
/// target tersmoothing ala Platt) dengan Newton deterministik.
fn platt_fit(decisions: &[f64], ys: &[f64]) -> (f64, f64) {
    let n_pos = ys.iter().filter(|&&y| y > 0.0).count() as f64;
    let n_neg = ys.len() as f64 - n_pos;
    let t_pos = (n_pos + 1.0) / (n_pos + 2.0);
    let t_neg = 1.0 / (n_neg + 2.0);
    let (mut a, mut b) = (0.0f64, ((n_neg + 1.0) / (n_pos + 1.0)).ln());
    for _ in 0..100 {
        let (mut ga, mut gb) = (0.0f64, 0.0f64);
        let (mut haa, mut hab, mut hbb) = (1e-12f64, 0.0f64, 1e-12f64);
        for (i, &d) in decisions.iter().enumerate() {
            let t = if ys[i] > 0.0 { t_pos } else { t_neg };
            let p = 1.0 / (1.0 + (a * d + b).exp());
            let diff = t - p;
            ga += d * diff;
            gb += diff;
            let w = p * (1.0 - p);
            haa += d * d * w;
            hab += d * w;
            hbb += w;
        }
        let det = haa * hbb - hab * hab;
        if det.abs() < 1e-18 {
            break;
        }
        let da = -(hbb * ga - hab * gb) / det;
        let db = -(-hab * ga + haa * gb) / det;
        a += da;
        b += db;
        if da.abs() < 1e-10 && db.abs() < 1e-10 {
            break;
        }
    }
    (a, b)
}

fn decision(
    xs: &[FeatureVector],
    ys: &[f64],
    idx: &[usize],
    alphas: &[f64],
    bias: f64,
    gamma: f64,
    x: &[f64],
) -> f64 {
    idx.iter()
        .filter(|&&i| alphas[i] > 0.0)
        .map(|&i| alphas[i] * ys[i] * rbf(&xs[i], x, gamma))
        .sum::<f64>()
        + bias
}

/// SMO sederhana deterministik (Platt) untuk SVM RBF biner.
/// Mengembalikan (alpha per indeks global, bias).
fn smo(
    xs: &[FeatureVector],
    ys: &[f64],
    idx: &[usize],
    gamma: f64,
    c: f64,
) -> (Vec<f64>, f64) {
    let n = xs.len();
    let mut alphas = vec![0.0f64; n];
    let mut bias = 0.0f64;
    let tol = 1e-4;
    let eps = 1e-6;
    for _pass in 0..200 {
        let mut changed = 0;
        for &i in idx {
            let ei = decision(xs, ys, idx, &alphas, bias, gamma, &xs[i]) - ys[i];
            let ri = ys[i] * ei;
            if !((ri < -tol && alphas[i] < c) || (ri > tol && alphas[i] > 0.0)) {
                continue;
            }
            // Pasangan j dengan |Ei - Ej| terbesar (deterministik).
            let mut best_j = None;
            let mut best_gap = -1.0f64;
            let mut best_ej = 0.0f64;
            for &j in idx {
                if j == i {
                    continue;
                }
                let ej = decision(xs, ys, idx, &alphas, bias, gamma, &xs[j]) - ys[j];
                let gap = (ei - ej).abs();
                if gap > best_gap {
                    best_gap = gap;
                    best_j = Some(j);
                    best_ej = ej;
                }
            }
            let Some(j) = best_j else { continue };
            let ej = best_ej;
            let (ai_old, aj_old) = (alphas[i], alphas[j]);
            let (lo, hi) = if ys[i] != ys[j] {
                ((aj_old - ai_old).max(0.0), (c + aj_old - ai_old).min(c))
            } else {
                ((ai_old + aj_old - c).max(0.0), (ai_old + aj_old).min(c))
            };
            if lo >= hi {
                continue;
            }
            let kii = rbf(&xs[i], &xs[i], gamma);
            let kjj = rbf(&xs[j], &xs[j], gamma);
            let kij = rbf(&xs[i], &xs[j], gamma);
            let eta = 2.0 * kij - kii - kjj;
            if eta >= 0.0 {
                continue;
            }
            let mut aj = aj_old - ys[j] * (ei - ej) / eta;
            aj = aj.clamp(lo, hi);
            if (aj - aj_old).abs() < eps {
                continue;
            }
            let ai = ai_old + ys[i] * ys[j] * (aj_old - aj);
            alphas[i] = ai;
            alphas[j] = aj;
            let b1 = bias - ei - ys[i] * (ai - ai_old) * kii - ys[j] * (aj - aj_old) * kij;
            let b2 = bias - ej - ys[i] * (ai - ai_old) * kij - ys[j] * (aj - aj_old) * kjj;
            bias = if ai > 0.0 && ai < c {
                b1
            } else if aj > 0.0 && aj < c {
                b2
            } else {
                (b1 + b2) / 2.0
            };
            changed += 1;
        }
        if changed == 0 {
            break;
        }
    }
    (alphas, bias)
}

// ---------------------------------------------------------------------------
// Path scriptfiles + plugin
// ---------------------------------------------------------------------------

/// Batasi path file ke relatif di bawah `scriptfiles/`.
pub fn scriptfiles_path(rel: &str) -> Option<PathBuf> {
    let path = Path::new(rel);
    if rel.is_empty() || path.is_absolute() {
        return None;
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return None;
    }
    Some(Path::new("scriptfiles").join(path))
}

#[derive(Default)]
pub struct SampMlPlugin {
    classifiers: Arc<Mutex<HashMap<i32, SvmClassifier>>>,
    next_id: Arc<Mutex<i32>>,
}

impl Plugin for SampMlPlugin {
    fn name(&self) -> &'static str {
        "sampml"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn on_load(&mut self, host: &Host) -> Result<(), String> {
        let classifiers = self.classifiers.clone();
        let next_id = self.next_id.clone();
        macro_rules! reg {
            ($name:literal, $sig:literal, $body:expr) => {{
                let classifiers = classifiers.clone();
                host.register_native($name, $sig, move |call: &mut NativeCall| {
                    let classifiers = &classifiers;
                    $body(call, classifiers)
                })
                .map_err(|e| format!("{} gagal daftar: {e}", $name))?;
            }};
        }
        // CreateClassifier butuh next_id sendiri.
        {
            let classifiers = classifiers.clone();
            host.register_native("SampML_CreateClassifier", "", move |_call: &mut NativeCall| {
                let mut id = next_id.lock().unwrap();
                let new_id = *id;
                *id += 1;
                classifiers
                    .lock()
                    .unwrap()
                    .insert(new_id, SvmClassifier::new());
                new_id
            })
            .map_err(|e| format!("SampML_CreateClassifier gagal daftar: {e}"))?;
        }
        reg!("SampML_DestroyClassifier", "i", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            i32::from(cl.lock().unwrap().remove(&call.cell(0)).is_some())
        });
        reg!("SampML_AddSample", "iiai", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            let (id, label, count) = (call.cell(0), call.cell(1), call.cell(3));
            if count <= 0 {
                return 0;
            }
            let cells = call.array(2);
            if (cells.len() as i32) < count {
                return 0;
            }
            let features: Vec<f64> = cells[..count as usize]
                .iter()
                .map(|&c| f64::from(f32::from_bits(c as u32)))
                .collect();
            match cl.lock().unwrap().get_mut(&id) {
                Some(svm) => i32::from(svm.add_sample(label != 0, features).is_ok()),
                None => 0,
            }
        });
        reg!("SampML_LoadDataset", "iis", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            let (id, label, rel) = (call.cell(0), call.cell(1), call.string(2));
            let Some(path) = scriptfiles_path(&rel) else { return 0 };
            let Ok(text) = std::fs::read_to_string(&path) else { return 0 };
            let Ok(samples) = parse_dataset(&text) else { return 0 };
            let mut guard = cl.lock().unwrap();
            let Some(svm) = guard.get_mut(&id) else { return 0 };
            let mut added = 0;
            for s in samples {
                if svm.add_sample(label != 0, s).is_ok() {
                    added += 1;
                } else {
                    return 0;
                }
            }
            added
        });
        reg!("SampML_SampleCount", "ii", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            match cl.lock().unwrap().get(&call.cell(0)) {
                Some(svm) => svm.sample_count(call.cell(1) != 0) as i32,
                None => -1,
            }
        });
        reg!("SampML_Train", "i", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            match cl.lock().unwrap().get_mut(&call.cell(0)) {
                Some(svm) => i32::from(svm.train().is_ok()),
                None => 0,
            }
        });
        reg!("SampML_Test", "iai", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            let (id, count) = (call.cell(0), call.cell(2));
            if count <= 0 {
                return f32::to_bits(-1.0) as i32;
            }
            let cells = call.array(1);
            if (cells.len() as i32) < count {
                return f32::to_bits(-1.0) as i32;
            }
            let features: Vec<f64> = cells[..count as usize]
                .iter()
                .map(|&c| f64::from(f32::from_bits(c as u32)))
                .collect();
            match cl.lock().unwrap().get(&id).and_then(|svm| svm.test(&features)) {
                Some(p) => f32::to_bits(p as f32) as i32,
                None => f32::to_bits(-1.0) as i32,
            }
        });
        reg!("SampML_Serialize", "is", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            let (id, rel) = (call.cell(0), call.string(1));
            let Some(path) = scriptfiles_path(&rel) else { return 0 };
            let text = match cl.lock().unwrap().get(&id).map(|svm| svm.serialize()) {
                Some(Ok(t)) => t,
                _ => return 0,
            };
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            i32::from(std::fs::write(&path, text).is_ok())
        });
        reg!("SampML_Deserialize", "is", |call: &mut NativeCall, cl: &Arc<Mutex<HashMap<i32, SvmClassifier>>>| {
            let (id, rel) = (call.cell(0), call.string(1));
            let Some(path) = scriptfiles_path(&rel) else { return 0 };
            let Ok(text) = std::fs::read_to_string(&path) else { return 0 };
            match cl.lock().unwrap().get_mut(&id) {
                Some(svm) => i32::from(svm.deserialize(&text).is_ok()),
                None => 0,
            }
        });
        Ok(())
    }
}

export_plugin!(SampMlPlugin);

#[cfg(test)]
mod tests {
    use super::*;

    fn trained_demo() -> SvmClassifier {
        // Positif di sekitar (2,2), negatif di sekitar (-2,-2).
        let mut svm = SvmClassifier::new();
        for i in 0..8 {
            let d = i as f64 * 0.1;
            svm.add_sample(true, vec![2.0 + d, 2.0 - d]).unwrap();
            svm.add_sample(false, vec![-2.0 - d, -2.0 + d]).unwrap();
        }
        svm.train().unwrap();
        svm
    }

    #[test]
    fn ledger_inc_asli_kosong_native_port_9() {
        assert!(ORIGINAL_NATIVES.is_empty() && ORIGINAL_FORWARDS.is_empty());
        assert_eq!(NATIVES.len(), 9);
    }

    #[test]
    fn dataset_reader_writer_roundtrip() {
        let samples = parse_dataset("1 2 3\n4.5 -6 7e0\n\n").unwrap();
        assert_eq!(samples, vec![vec![1.0, 2.0, 3.0], vec![4.5, -6.0, 7.0]]);
        let text = format_dataset(&samples);
        assert_eq!(parse_dataset(&text).unwrap(), samples);
        assert!(parse_dataset("1 2\n3\n").is_err(), "panjang tak konsisten");
        assert!(parse_dataset("1 x\n").is_err());
    }

    #[test]
    fn svm_train_test_probabilitas() {
        let svm = trained_demo();
        assert!(svm.is_trained());
        let p_pos = svm.test(&[2.2, 1.9]).unwrap();
        let p_neg = svm.test(&[-2.2, -1.9]).unwrap();
        assert!(p_pos > 0.8, "positif {p_pos}");
        assert!(p_neg < 0.2, "negatif {p_neg}");
        assert_eq!(svm.test(&[1.0]), None, "panjang fitur salah");
        // Belum terlatih / satu kelas saja gagal bersih.
        let mut empty = SvmClassifier::new();
        assert!(empty.train().is_err());
        empty.add_sample(true, vec![1.0]).unwrap();
        assert!(empty.train().is_err());
        assert_eq!(empty.test(&[1.0]), None);
    }

    #[test]
    fn svm_nonlinear_rbf() {
        // XOR-ish: RBF harus bisa memisahkan yang linear tidak bisa.
        let mut svm = SvmClassifier::new();
        for (x, y, pos) in [
            (1.0, 1.0, true),
            (-1.0, -1.0, true),
            (1.0, -1.0, false),
            (-1.0, 1.0, false),
            (1.2, 0.9, true),
            (-0.9, -1.2, true),
            (0.9, -1.2, false),
            (-1.2, 0.9, false),
        ] {
            svm.add_sample(pos, vec![x, y]).unwrap();
        }
        svm.train().unwrap();
        assert!(svm.test(&[1.0, 1.0]).unwrap() > 0.5);
        assert!(svm.test(&[1.0, -1.0]).unwrap() < 0.5);
    }

    #[test]
    fn serialize_deserialize_roundtrip() {
        let svm = trained_demo();
        let text = svm.serialize().unwrap();
        let mut loaded = SvmClassifier::new();
        loaded.deserialize(&text).unwrap();
        let a = svm.test(&[2.2, 1.9]).unwrap();
        let b = loaded.test(&[2.2, 1.9]).unwrap();
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        assert!(loaded.deserialize("model dlib biner").is_err());
        assert!(SvmClassifier::new().serialize().is_err());
    }

    #[test]
    fn path_scriptfiles_terbatas() {
        assert!(scriptfiles_path("model.dat").is_some());
        assert!(scriptfiles_path("dataset/positive.dat").is_some());
        assert!(scriptfiles_path("../server.cfg").is_none());
        assert!(scriptfiles_path("/etc/passwd").is_none());
        assert!(scriptfiles_path("").is_none());
    }
}
