# sampml — QA ledger (Rust, Fase 8)

Clean-room dari README publik YashasSamaga/sampml (MIT, repo
terarsip): `README.md`, `sampml/README.md`,
`examples/anti-aimbot/README.md`, `training/README.md`, dan
`aimbot_dc.inc`. Source asli tidak dibaca. `aimbot_dc.inc` asli
disertakan apa adanya di `pawn/`.

| Item | Angka |
|---|---|
| Native/forward `.inc` asli | 0/0 (`aimbot_dc.inc` murni enum + stock Pawn) |
| Library README | feature_vector, data::reader, data::write, svm_classifier (set_samples/train/serialize/deserialize/test) — terimplementasi |
| Native Rust-port baru | 9 `SampML_*` (bukan klaim kompatibel asli) |
| Test crate | 6 (ledger, dataset roundtrip, SVM probabilitas, RBF non-linear XOR, serialize roundtrip, path terbatas) |

Terimplementasi: dataset teks satu vektor per baris (format
`data::reader` sama, dataset lama bisa dipakai), SVM kernel RBF
(SMO deterministik) + normalisasi mean/std + cross-validation
3-fold memilih gamma/C (grid kecil) seperti janji README,
`test()` = probabilitas positif, serialize/deserialize teks,
path file terbatas `scriptfiles/`.

BELUM TERBUKTI / batas:
- Nama native plugin deteksi anti-aimbot asli tidak terpublikasi
  di `.inc`/README → backward-compat `.pwn` yang memanggil native
  asli BELUM (tidak dikarang). Stock `aimbot_dc.inc` jalan apa
  adanya di atas native core biasa.
- Format model dlib asli (`svm_classifier.dat`, `dnn_classifier.dat`,
  `rf_classifier.dat`) tidak dibaca; serialize format teks port
  ini, model dilatih ulang dari dataset teks.
- Program training contoh (transformer/analyzer/rf/dnn/combined)
  di luar permukaan library/plugin; hanya SVM classifier README
  yang diporting, RF/DNN BELUM.
- Akurasi terhadap dataset aimbot asli tidak diuji (dataset tidak
  disertakan/dibaca); teruji data sintetis terpisah + XOR.

Credits: YashasSamaga. Licence MIT dipertahankan. Repo asli
terarsip — fork tetap bisa dibuat, label forked dipertahankan.
