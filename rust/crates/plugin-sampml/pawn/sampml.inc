// sampml Rust port (Fase 8) — permukaan native BARU port Rust.
// Plugin deteksi asli YashasSamaga/sampml tidak menerbitkan daftar
// native di aimbot_dc.inc/README, jadi nama di bawah ini BUKAN
// klaim kompatibel dengan plugin asli. aimbot_dc.inc asli
// (E_SHOT_VECTOR + EncodeShotVector/CollectDataOPWS) disertakan
// terpisah apa adanya.
//
// Label: 1 = positif (mis. aimbot), 0 = negatif.
// Path file relatif di bawah scriptfiles/.

#if defined _sampml_rust_included
	#endinput
#endif
#define _sampml_rust_included

native SampML_CreateClassifier();
native SampML_DestroyClassifier(classifierid);
native SampML_AddSample(classifierid, label, const Float:features[], count);
native SampML_LoadDataset(classifierid, label, const path[]);
native SampML_SampleCount(classifierid, label);
native SampML_Train(classifierid);
native Float:SampML_Test(classifierid, const Float:features[], count);
native SampML_Serialize(classifierid, const path[]);
native SampML_Deserialize(classifierid, const path[]);
