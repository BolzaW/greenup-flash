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
│   ├── auth.rs               # Calcul du jeton de session bootloader (CRC-16 d'identification)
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

## ⚠️ Avertissements Sécurité, Garantie & Cadre Légal

### 1. Indépendance & Marques déposées
Ce projet est un outil open-source indépendant, **non affilié à, non soutenu par, et non approuvé par le groupe Legrand**. Les noms **Legrand®** et **Green'up™** sont des marques déposées de leurs propriétaires respectifs, citées exclusivement à titre de référence matérielle et de compatibilité. Ce dépôt ne contient ni ne redistribue aucun binaire ou code source propriétaire.

### 2. Sécurité électrique & Risques matériels
- Une borne de recharge véhicule électrique est un **équipement de puissance manipulant des tensions et courants dangereux (230 V / 400 V — jusqu'à 32 A)**, présentant des risques graves d'**électrocution, d'arc électrique, de surchauffe et d'incendie** en cas de dysfonctionnement, d'installation non conforme ou de modification logicielle inappropriée.
- **Toute manipulation à l'intérieur de la borne doit se faire HORS TENSION :** le port USB de la carte de puissance étant situé à l'intérieur du boîtier, **coupez impérativement l'alimentation au disjoncteur** (et vérifiez l'absence de tension) avant d'ouvrir le capot ou de brancher/débrancher le câble USB.
- **Toute mise sous tension doit se faire CAPOT FERMÉ :** ne mettez **jamais** la borne sous tension capot ouvert. Refermez et fixez le capot avant de réarmer le disjoncteur pour lancer `greenup-flash`, puis coupez de nouveau l'alimentation avant de rouvrir la borne pour retirer le câble USB.
- Débranchez impérativement tout véhicule avant toute lecture ou écriture en mémoire Flash (`State:A` requis).
- N'utilisez jamais un firmware modifié sans vérifier la conformité de votre installation électrique (protections différentielles, disjoncteur, section de câble, serrage des borniers).

### 3. Perte de garantie & Clause de non-responsabilité (« TEL QUEL » / « AS IS »)
- La modification du firmware d'origine **entraîne la perte immédiate de la garantie constructeur** ainsi que de toute certification ou homologation associée à l'équipement d'origine.
- **LOGICIEL LIVRÉ « TEL QUEL » (« AS IS ») :** Conformément à la [licence MIT](LICENSE), ce logiciel et les correctifs associés sont fournis **sans aucune garantie d'aucune sorte**, expresse ou implicite (y compris, sans s'y limiter, les garanties de qualité marchande, d'adéquation à un usage particulier, d'absence de défaut ou de sécurité).
- **En aucun cas** les auteurs ou contributeurs ne pourront être tenus responsables de tout dommage direct, indirect, matériel, corporel, perte financière, sinistre électrique ou incendie résultant de l'utilisation, de l'incapacité d'utilisation ou de la modification d'un équipement à l'aide de cet outil. **Vous assumez l'entière et exclusive responsabilité** de toute opération effectuée sur votre matériel.

### 4. Cadre légal (Interopérabilité & Correction d'erreurs)
Ce projet est développé et partagé à des fins d'étude, d'interopérabilité et de correction d'erreurs sur des équipements légitimement acquis par leurs propriétaires, dans le cadre de la **directive européenne 2009/24/CE** (et des articles L.122-6-1 et suivants du Code de la propriété intellectuelle).
