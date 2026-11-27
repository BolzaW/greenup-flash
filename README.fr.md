# ⚡ Greenup-Flash (`greenup-flash`)

[🇬🇧 Read in English](README.md)

> [!CAUTION]
> ### ⚡ Avertissement de Sécurité Électrique & Décharge Totale de Responsabilité
>
> **Danger Haute Tension (230 V / 400 V — jusqu'à 32 A) :**
> Des tensions électriques mortelles sont présentes à l'intérieur de la borne de recharge.
> - **Toute manipulation à l'intérieur de la borne doit se faire HORS TENSION :** le port USB de la carte de puissance étant situé à l'intérieur du boîtier, coupez impérativement l'alimentation au disjoncteur en amont (et vérifiez l'absence de tension) avant d'ouvrir le capot ou de brancher/débrancher le câble USB.
> - **Toute mise sous tension doit se faire CAPOT FERMÉ :** ne mettez **jamais** la borne sous tension capot ouvert. Refermez et fixez le capot avant de réarmer le disjoncteur pour exécuter `greenup-flash`, puis coupez de nouveau l'alimentation avant de rouvrir la borne pour retirer le câble USB.
> - **Débranchez tout véhicule** avant toute lecture ou écriture en mémoire Flash (`State:A` obligatoire).
>
> **Perte de garantie & Clause de non-responsabilité (« TEL QUEL » / « AS IS ») :**
> - La modification du firmware d'origine **entraîne la perte immédiate de la garantie constructeur** et de toute homologation associée à l'équipement d'origine.
> - **LOGICIEL LIVRÉ « TEL QUEL » (« AS IS ») :** Conformément à la [licence MIT](LICENSE), ce logiciel et les correctifs associés sont fournis **sans aucune garantie d'aucune sorte**, expresse ou implicite (y compris les garanties de qualité marchande, d'adéquation à un usage particulier, d'absence de défaut ou de sécurité).
> - **En aucun cas** les auteurs ou contributeurs ne pourront être tenus responsables de tout dommage direct, indirect, matériel, corporel, perte financière, sinistre électrique ou incendie résultant de l'utilisation, de l'incapacité d'utilisation ou de la modification d'un équipement. **Vous assumez l'entière et exclusive responsabilité** de toute opération effectuée sur votre matériel.

> **Utilitaire CLI & assistant interactif multiplateforme en Rust permettant de sauvegarder, patcher en mémoire et flasher en toute sécurité le firmware de la carte de puissance ATmega2560 des bornes Legrand Green'up Premium — sans jamais distribuer d'octet propriétaire Legrand.**

---

## 🎯 Fonctionnalités clés

- **Zéro code propriétaire redistribué** : Les correctifs open-source sont embarqués sous forme de manifestes JSON différentiels (`patches/*.json`), appliqués localement sur votre propre sauvegarde.
- **Double verrou cryptographique SHA-256** : Vérification stricte du SHA-256 du firmware source avant patch **et** du binaire reconstruit avant toute écriture en Flash.
- **Modèle de confiance à 3 niveaux & contrôles AVR/Legrand (`flash`)** :
  - *Niveau 1 (Whitelist)* : Les firmwares officiels Legrand certifiés (et futurs firmwares custom figés) sont autorisés directement.
  - *Niveau 2 (Backup local authentifié)* : Chaque dump (`backup` / `install-custom`) génère un reçu `.meta.json` lié au numéro de série de la borne et au SHA-256, permettant de re-flasher votre propre sauvegarde sur cette même borne même si la version n'est pas encore en whitelist.
  - *Niveau 3 (Mode expert CLI `--allow-unverified`)* : Option CLI explicite (absente du wizard) imposant les contrôles AVR ATmega2560, la protection du bootloader (`< 0x3E000`), la vérification des chaînes UART Legrand vitales et la saisie de `FLASH`.
- **Sauvegarde automatique horodatée** : Chaque opération `install-custom` crée au préalable un dump de la Flash d'origine dans `./backups/` (ignoré par Git).
- **Sécurité matérielle & OS** : Refus d'entrer en bootloader si la borne n'est pas au repos (`State:A`, véhicule débranché) et contrôle `/proc/<pid>/fd` sous Linux pour empêcher toute collision série avec un service actif (`greenup-link`, stack Java).
- **Assistant interactif bilingue (FR / EN)** : Lancez `greenup-flash` sans argument pour obtenir un menu guidé style Clonezilla, ou utilisez les sous-commandes CLI directes.

---

## 🔍 Audit de sécurité & Transparence du patch (`V01.19.02` → `V00.11.90`)

Il est légitime de ne pas vouloir flasher des octets opaques sur une borne 230 V / 32 A. L'intégralité du patch custom est documentée et vérifiable indépendamment :

- **97,43 % intact :** Sur les `147 602` octets du firmware officiel `V01.19.02`, **`143 815` octets restent 100 % identiques** — incluant toutes les protections électriques (machine d'état CP/PP IEC 61851-1, pilotage contacteur, détections surintensité/terre, sondes thermiques, watchdog et bootloader STK500v2 `>= 0x3E000`).
- **Présentation des fonctionnalités (EN) :** [`docs/patches/v01_19_02_to_v00_11_90/FEATURES.md`](docs/patches/v01_19_02_to_v00_11_90/FEATURES.md) (guide fonctionnel : `About?`, `TICInf?`, `TICMode:0..4`, consigne `0,1 A` et correctif TIC Standard).
- **Fiche d'audit complète (EN) :** [`docs/patches/v01_19_02_to_v00_11_90/AUDIT.md`](docs/patches/v01_19_02_to_v00_11_90/AUDIT.md) (empreintes SHA-256, zones intactes, flags `avr-gcc` et commandes `avr-objdump` pour vérifier soi-même).
- **Cartographie des hooks (EN) :** [`docs/patches/v01_19_02_to_v00_11_90/snippets/hooks_map.md`](docs/patches/v01_19_02_to_v00_11_90/snippets/hooks_map.md) (les 98 segments du JSON expliqués un par un).
- **Code source C++ exact :** [`tic_patch.cpp`](docs/patches/v01_19_02_to_v00_11_90/snippets/tic_patch.cpp), [`custom_commands.cpp`](docs/patches/v01_19_02_to_v00_11_90/snippets/custom_commands.cpp), [`custom_state.h`](docs/patches/v01_19_02_to_v00_11_90/snippets/custom_state.h).

---

## 🛠️ Prérequis & Compilation depuis les sources

- **Rust** (édition 2024, `rustc >= 1.85`)
- **`avrdude` >= 6.3** dans le `PATH` (ou fourni via `--avrdude-path`, ou placé à côté de l'exécutable sous Windows)
- Les crates protocolaires (`greenup-protocol`, `greenup-driver`) sont récupérées automatiquement par Cargo depuis [`BolzaW/greenup-link`](https://github.com/BolzaW/greenup-link) (`v2.0.0`).

---

## 🚀 Utilisation (Assistant interactif & CLI)

```bash
# Lancer l'assistant interactif bilingue (FR / EN)
./greenup-flash
./greenup-flash --lang fr

# Afficher l'aide générale
cargo run -- --help

# Diagnostiquer une borne connectée et vérifier la compatibilité de patch
cargo run -- info --port /dev/ttyUSB0

# Sauvegarder la Flash actuelle via le bootloader STK500v2 dans ./backups/
cargo run -- backup --port /dev/ttyUSB0

# Pipeline complet rigide : info -> bootloader -> backup -> update (si 1.17.77/1.18.10) -> patch custom -> info -> bootloader -> flash
cargo run -- install-custom --port /dev/ttyUSB0

# Flasher un firmware Intel HEX autorisé (liste blanche ou backup .meta.json vérifié) sur la borne
cargo run -- flash ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port /dev/ttyUSB0

# Appliquer un patch custom embarqué en local sur un fichier .hex officiel V01.19.02
cargo run -- patch FirmwareBoardA-V01_19_02.hex patched_v00_11_90.hex

# Mettre à jour en local un fichier .hex officiel (V01.17.77 ou V01.18.10 -> V01.19.02 via bsdiff embarqué)
cargo run -- update FirmwareBoardA-V01_18_10.hex FirmwareBoardA-V01_19_02.hex
```

### Cross-compilation pour Raspberry Pi (`aarch64`)

```bash
cargo build --release --target aarch64-unknown-linux-gnu
```

---

## 📂 Structure du dépôt

```text
greenup-flash/
├── .cargo/config.toml        # Configuration cross-compilation (aarch64, etc.)
├── locales/                  # Fichiers de traduction FR / EN embarqués (locales/fr.json, locales/en.json)
├── patches/                  # Patchs custom JSON et deltas officiels bsdiff embarqués
├── backups/                  # Sauvegardes locales horodatées (.hex + .meta.json, ignorées par Git)
├── src/
│   ├── main.rs               # Point d'entrée
│   ├── cli.rs                # Définition des arguments et sous-commandes (clap)
│   ├── wizard.rs             # Assistant interactif guidé à choix multiples (dialoguer)
│   ├── i18n.rs               # Support bilingue FR / EN
│   ├── patch.rs              # Chargement, application et double vérification SHA-256
│   ├── bsdiff_update.rs      # Moteur BSDIFF40 en Rust pur (V01.17.77 / V01.18.10 -> V01.19.02)
│   ├── whitelist.rs          # Liste blanche SHA-256 des firmwares officiels
│   ├── firmware_trust.rs     # Confiance à 3 niveaux, reçus .meta.json et contrôles AVR/Legrand
│   ├── intel_hex.rs          # Décodeur/encodeur Intel HEX (> 64 Ko pour ATmega2560)
│   ├── avrdude.rs            # Détection, contrôle version >= 6.3 et invocation d'avrdude
│   ├── auth.rs               # Calcul du jeton de session bootloader (CRC-16 d'identification)
│   ├── bootloader_debug.rs   # Menu de diagnostic bootloader STK500v2 (--debug)
│   ├── serial_client.rs      # Client série synchrone + détection de conflit Linux /proc/<pid>/fd
│   └── commands/             # Implémentation des sous-commandes (info, backup, install-custom, flash, patch, update)
└── Cargo.toml
```

---

## 🧩 Écosystème

- **[`greenup-heart`](https://github.com/BolzaW/greenup-heart)** : Rétro-ingénierie du firmware ATmega2560 et correctifs chirurgicaux.
- **`greenup-flash`** *(ce dépôt)* : Utilitaire de sauvegarde, patch sans binaire propriétaire et flashage sécurisé.
- **[`greenup-link`](https://github.com/BolzaW/greenup-link)** : Passerelle de supervision sur Raspberry Pi (API REST, MQTT, EVCC, Home Assistant).
- **`greenup-rapi`** : Firmware alternatif open-source compatible OpenEVSE RAPI.

---

## ⚖️ Mentions légales & Marques

- **Indépendance & Marques déposées :** Ce projet est un outil open-source indépendant, **non affilié à, non soutenu par, et non approuvé par le groupe Legrand**. Les noms **Legrand®** et **Green'up™** sont des marques déposées de leurs propriétaires respectifs, citées exclusivement à titre de compatibilité matérielle.
- **Cadre légal :** Ce projet est développé et partagé à des fins d'étude, d'interopérabilité et de correction d'erreurs sur des équipements légitimement acquis par leurs propriétaires, dans le cadre de la **directive européenne 2009/24/CE** (et des articles L.122-6-1 et suivants du Code de la propriété intellectuelle).
