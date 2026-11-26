# ⚡ Greenup-Flash (`greenup-flash`)

> **Utilitaire CLI multiplateforme en Rust permettant de sauvegarder, patcher en mémoire et flasher en toute sécurité le firmware de la carte de puissance ATmega2560 des bornes Legrand Green'up Premium — sans jamais distribuer d'octet propriétaire Legrand.**

---

## 🎯 Objectifs

- **Zéro code propriétaire redistribué** : Les correctifs et extensions open-source sont embarqués sous forme de manifestes JSON différentiels (`patches/*.json`), appliqués directement sur le dump local de votre borne.
- **Double verrou cryptographique SHA-256** : Vérification stricte de l'empreinte SHA-256 du firmware source avant patch **et** du binaire reconstruit avant toute écriture en Flash.
- **Sauvegarde automatique horodatée** : Chaque opération de flash crée au préalable une copie intégrale de la Flash d'origine dans `./backups/` (non suivie par Git).
- **Sécurité matérielle** : Refus d'entrer en bootloader si la borne n'est pas au repos complet (`State:A`, véhicule débranché) et calcul automatique du code constructeur `UpdateAuth:`.

---

## 🛠️ Prérequis & Environnement de dev

- **Environnement de développement (Windows) :** Le build, les tests et la cross-compilation sont exécutés sous **WSL (Ubuntu)** — comme pour `greenup-link` — via `wsl -e bash -lc 'cargo ...'` (toolchain Rust, `avrdude` et `aarch64-linux-gnu-gcc` déjà installés côté WSL).
- **Rust** (édition 2024, `rustc >= 1.85`)
- **`avrdude`** installé dans le `PATH` (ou fourni via `--avrdude-path`, ou présent à côté de l'exécutable sous Windows)
- Le dépôt frère [`greenup-link`](https://github.com/BolzaW/greenup-link) cloné au même niveau (`../greenup-link`) pour les crates `greenup-protocol` et `greenup-driver`

---

## 🚀 Commandes CLI (V1)

```bash
# Afficher l'aide générale
cargo run -- --help

# Identifier une borne connectée et vérifier la disponibilité d'un patch compatible
cargo run -- info --port COM3

# Sauvegarder la Flash actuelle de la borne via le bootloader STK500v2
cargo run -- backup --port COM3

# Pipeline complet : pré-checks -> backup -> patch vérifié SHA-256 -> flash + vérification -> contrôle post-reboot
cargo run -- flash --port COM3

# Restaurer une sauvegarde Intel HEX d'origine
cargo run -- restore ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port COM3

# Appliquer le patch hors-ligne sur un fichier Intel HEX sans borne connectée
cargo run -- patch-only FirmwareBoardA-V01_19_02.hex patched_v00_11_90.hex
```

---

## 📂 Structure du dépôt

```text
greenup-flash/
├── .cargo/config.toml        # Configuration cross-compilation (aarch64, etc.)
├── patches/                  # Manifestes JSON de patchs différentiels embarqués via include_str!
├── backups/                  # Sauvegardes locales horodatées (.hex, ignorées par Git)
├── src/
│   ├── main.rs               # Point d'entrée CLI
│   ├── cli.rs                # Définition des arguments et sous-commandes (clap)
│   ├── patch.rs              # Chargement, application et vérification SHA-256 des manifestes
│   ├── avrdude.rs            # Détection et invocation d'avrdude (STK500v2 / wiring)
│   ├── auth.rs               # Calcul du code UpdateAuth: Legrand / custom
│   └── commands/             # Implémentation des sous-commandes (info, backup, flash, restore, patch-only)
├── Cargo.toml
└── PLAN_GREENUP_FLASHER_V1.md
```

---

## 🧩 Écosystème

- **[`greenup-heart`](https://github.com/BolzaW/greenup-heart)** : Rétro-ingénierie du firmware ATmega2560 et correctifs chirurgicaux.
- **`greenup-flash`** *(ce dépôt)* : Utilitaire de sauvegarde, patch sans binaire propriétaire et flashage sécurisé.
- **[`greenup-link`](https://github.com/BolzaW/greenup-link)** : Passerelle de supervision sur Raspberry Pi (API REST, MQTT, EVCC, Home Assistant).
- **`greenup-rapi`** : Firmware alternatif open-source compatible OpenEVSE RAPI.

---

## ⚠️ Avertissement Sécurité & Cadre Légal

> **Attention :** Une borne de recharge manipule des tensions et courants dangereux (**230 V / 400 V — jusqu'à 32 A**). Débranchez systématiquement tout véhicule avant toute opération de lecture ou de mise à jour firmware. Ce projet est fourni à des fins éducatives, de recherche et d'interopérabilité (directive européenne 2009/24/CE), sous l'entière responsabilité de l'utilisateur.
