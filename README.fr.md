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

---

## ❓ Qu'est-ce que greenup-flash ?

**greenup-flash** a été développé en parallèle du projet [`greenup-link`](https://github.com/BolzaW/greenup-link) afin de permettre de **mettre à jour ou de rétrograder le logiciel de l'ATmega2560** de la carte de puissance des bornes de recharge Legrand Green'up Premium, en toute sécurité et depuis n'importe quel ordinateur.

En plus de cela, il permet d'appliquer un **patch correctif sur le code original Legrand** (`V01.19.02` → `V00.11.92`, avec mise à jour directe depuis `V00.11.91`), qui corrige et enrichit le firmware d'origine — voir la [présentation des fonctionnalités](docs/patches/v01_19_02_to_v00_11_92/FEATURES.md) (en anglais) pour le détail.

<p align="center">
  <img src="docs/images/screenshot_v1.0.0.webp" alt="Assistant interactif greenup-flash v1.0.0" width="700">
</p>

---

## 🎯 Fonctionnalités clés

- **Patch correctif du logiciel Legrand** : Corrige le décodage TIC Standard du Linky et ajoute de nouvelles fonctions (`About?`, `TICInfo?` avec réinitialisation du cache SRAM après 30 s de perte du signal TIC, `TICMode`, `SessionCount?`, `TotalEnergy?`, consigne de courant au `0,1 A`, isolation mémoire SRAM). La liste complète des fonctions modifiées est détaillée dans la [**présentation des fonctionnalités**](docs/patches/v01_19_02_to_v00_11_92/FEATURES.md) (en anglais).
- **Zéro code propriétaire redistribué** : Les correctifs open-source sont embarqués sous forme de manifestes JSON différentiels, appliqués localement sur votre propre sauvegarde.
- **Double verrou cryptographique SHA-256** : Vérification stricte du firmware source avant patch **et** du binaire reconstruit avant toute écriture en Flash.
- **Uniquement des firmwares vérifiés** : Tout firmware écrit sur la borne est vérifié et contrôlé au préalable (versions officielles connues, vos propres sauvegardes authentifiées, contrôles de cohérence structurelle) afin d'éviter de flasher un logiciel potentiellement corrompu ou malveillant. Le bootloader n'est jamais modifié.
- **Sauvegarde automatique horodatée** : Chaque opération `install-custom` crée au préalable un dump de la Flash d'origine dans un dossier local `backups/`, accompagné d'un reçu lié à votre borne.
- **Sécurité matérielle & OS** : Refus d'entrer en bootloader si la borne n'est pas au repos (`State:A`, véhicule débranché) et, sous Linux, détection de tout service déjà en train d'utiliser le port série (`greenup-link`, stack Java) pour éviter les collisions.
- **Assistant interactif bilingue (FR / EN)** : Lancez `greenup-flash` sans argument pour obtenir un menu guidé, ou utilisez les sous-commandes CLI directes.
- **Vérification silencieuse & auto-mise à jour CLI** : Au démarrage, l'assistant interactif vérifie sur GitHub si une version plus récente est disponible et affiche une ligne dédiée le cas échéant (silencieux hors-ligne ou à jour). Lancez `greenup-flash self-update` pour télécharger, vérifier (SHA-256) et remplacer le binaire en place.

---

## 📦 Téléchargement & Installation

### 1. Télécharger le binaire

Les binaires précompilés sont publiés sur la [**page Releases**](https://github.com/BolzaW/greenup-flash/releases). Choisissez l'archive correspondant à votre machine :

| Plateforme | Archive | Usage typique |
| :--- | :--- | :--- |
| Windows 64 bits | `greenup-flash-<version>-windows-x64.zip` | La plupart des PC |
| Windows 32 bits | `greenup-flash-<version>-windows-x86.zip` | Anciens PC 32 bits |
| Linux x86_64 | `greenup-flash-<version>-linux-x86_64.zip` | PC fixe / portable |
| Linux ARM 64 bits | `greenup-flash-<version>-linux-aarch64.zip` | Raspberry Pi 3/4/5, Pi Zero 2 W (OS 64 bits) |
| Linux ARMv7 (legacy) | `greenup-flash-<version>-linux-armv7-legacy.zip` | Anciens Raspberry Pi OS 32 bits (ex. Kit de Communication Legrand) |
| macOS (Apple Silicon) | `greenup-flash-<version>-macos-arm64.zip` | Mac récents (M1 / M2 / M3 / M4) |

Chaque release fournit aussi un fichier `SHA256SUMS.txt` pour vérifier votre téléchargement.

### 2. Dépendance à `avrdude`

`greenup-flash` s'appuie sur [**`avrdude`**](https://github.com/avrdudes/avrdude) (version **6.3 ou supérieure**) pour dialoguer avec le bootloader de la borne.

- **Windows :** `avrdude` est **déjà intégré dans le zip** (à côté de `greenup-flash.exe`). Rien d'autre à installer : décompressez et lancez.
- **Linux :** installez-le avec votre gestionnaire de paquets, par exemple :
  ```bash
  sudo apt install avrdude
  ```
- **macOS (Apple Silicon) :** installez-le avec Homebrew (`greenup-flash` vérifie automatiquement `/opt/homebrew/bin/avrdude` et `/usr/local/bin/avrdude`) :
  ```bash
  brew install avrdude
  ```
  Si l'archive a été téléchargée via un navigateur, Gatekeeper place le binaire non signé en quarantaine ; retirez l'attribut une seule fois avant le premier lancement :
  ```bash
  chmod +x ./greenup-flash
  xattr -dr com.apple.quarantine ./greenup-flash
  ```
  *(Les mises à jour installées ensuite via `greenup-flash self-update` ne sont pas mises en quarantaine.)*
  Vous pouvez aussi indiquer un emplacement personnalisé avec `--avrdude-path <CHEMIN>`.

### 3. Raccorder la borne

Raccordez le **port USB Type-A** de la carte de puissance (situé sur le bord inférieur gauche de la carte, entre les borniers DIN et le tore de courant) à votre ordinateur (voir l'avertissement de sécurité ci-dessus : **secteur coupé** pour ouvrir la borne et brancher le câble, **capot fermé** pour remettre sous tension).

<p align="center">
  <img src="docs/images/usb_port_location.webp" alt="Localisation du port USB Type-A dans la borne Legrand Green'up Premium" width="700">
</p>

Sous Linux, votre utilisateur doit avoir accès au port série :
```bash
sudo usermod -aG dialout $USER   # puis se déconnecter / reconnecter
```
Si `greenup-link` (ou le service Java Legrand) tourne sur la même machine, arrêtez-le d'abord (ex. `sudo systemctl stop greenup-link`) : `greenup-flash` le détecte et refuse de continuer pour éviter toute collision série.

---

## 🚀 Utilisation

`greenup-flash` s'utilise de deux façons : l'**assistant interactif** (recommandé pour la plupart des utilisateurs) ou les **commandes CLI directes**.

### 🧙 Assistant interactif

Lancez le programme sans argument (depuis un terminal : `greenup-flash.exe` sous Windows, `./greenup-flash` sous Linux) :

```bash
./greenup-flash            # langue détectée automatiquement
./greenup-flash --lang fr  # forcer le français (ou --lang en)
```

Un bandeau affiche les patchs embarqués, l'état d'`avrdude` et le rappel de sécurité, puis un menu permet de choisir une action avec les flèches et `Entrée` :

| Entrée du menu | Fonction |
| :--- | :--- |
| **Installer le firmware custom** | Pipeline guidé complet : lit la borne, sauvegarde le firmware actuel, le met à jour si nécessaire, applique le patch custom et le flashe, avec une confirmation finale avant toute écriture. |
| **Diagnostiquer la borne** | Lit l'identité, la version du firmware et l'état de la borne, et indique quel patch/mise à jour est compatible. |
| **Sauvegarder le firmware actuel & l'EEPROM** | Copie la Flash de la borne (`.hex`) et l'EEPROM interne de 4 Ko (`.eeprom.hex`) dans `./backups/` avec un reçu de vérification. |
| **Flasher un firmware autorisé** | Écrit sur la borne un fichier `.hex` vérifié. |
| **Patcher un `.hex` officiel en local** | Applique le patch custom sur un fichier `V01.19.02`, sans borne connectée. |
| **Mettre à jour un `.hex` officiel en local** | Passe un fichier `V01.17.77` / `V01.18.10` en `V01.19.02`, sans borne connectée. |
| **Récupérer une borne bloquée au démarrage (rescue)** | Accroche le bootloader STK500v2 au démarrage à froid (sans `UpdateAuth`) pour vérifier l'identité via l'EEPROM et flasher un firmware officiel ou un backup vérifié lorsque la borne ne démarre plus. |
| **Restaurer une sauvegarde EEPROM 4 Ko** | Restaure une image `.eeprom.hex`, `.eep` ou `.bin` via STK500v2 (écriture différentielle, sauvegarde de sécurité pré-restauration, contrôle d'identité et vérification complète par relecture). |
| **Langue** | Bascule entre le français et l'anglais à la volée. |

L'assistant liste les ports série détectés ainsi que les fichiers `.hex` présents dans le dossier courant et dans `./backups/` : vous avez rarement quelque chose à saisir.

### ⌨️ Ligne de commande (CLI)

Toutes les actions de l'assistant sont aussi disponibles en sous-commandes directes (pratique pour les scripts ou une session SSH). Lancez `greenup-flash --help` ou `greenup-flash <commande> --help` pour le détail.

| Commande | Description |
| :--- | :--- |
| `info [--port <PORT>]` | Diagnostique la borne et vérifie la compatibilité des patchs. |
| `backup [--port <PORT>] [--out <FICHIER>] [--no-eeprom]` | Sauvegarde la Flash actuelle (`.hex`) et l'EEPROM interne de 4 Ko (`.eeprom.hex`) dans `./backups/` avec son reçu (`--no-eeprom` ignore l'EEPROM). |
| `install-custom [--port <PORT>]` | Pipeline complet : info → sauvegarde (Flash + EEPROM) → mise à jour (si nécessaire) → patch custom → flash → vérification. |
| `flash <FIRMWARE.hex> [--port <PORT>]` | Flashe un firmware vérifié (version officielle ou votre propre sauvegarde). |
| `rescue <FICHIER.hex>` | **Récupération d'urgence :** accroche le bootloader STK500v2 au démarrage à froid (fenêtre de 5 s, sans `UpdateAuth`), vérifie l'identité via l'EEPROM si disponible, et flashe un firmware officiel ou un backup vérifié. |
| `restore-eeprom <FICHIER> [--rescue] [--allow-mismatch]` | Restaure une image EEPROM 4 Ko (`.eeprom.hex`, `.eep` ou `.bin`) en STK500v2 natif (écriture différentielle, backup de sécurité et vérification SHA-256). Voir [`docs/EEPROM.md`](docs/EEPROM.md) (en anglais). |
| `patch <ENTREE.hex> <SORTIE.hex>` | Applique le patch custom en local sur un fichier officiel `V01.19.02`. |
| `update <ENTREE.hex> <SORTIE.hex>` | Met à jour en local un fichier officiel `V01.17.77` / `V01.18.10` vers `V01.19.02`. |
| `self-update [--check] [--force]` | Vérifie GitHub Releases et met à jour le binaire `greenup-flash` en place (vérifié via `SHA256SUMS.txt`). |

Options courantes : `--port <PORT>` (ex. `COM3`, `/dev/ttyUSB0` ; auto-détecté si omis), `--avrdude-path <CHEMIN>` et `--lang <fr|en>`.

```bash
# Diagnostiquer la borne
greenup-flash info --port /dev/ttyUSB0

# Sauvegarder le firmware actuel et l'EEPROM interne (4 Ko)
greenup-flash backup --port /dev/ttyUSB0

# Sauvegarder uniquement la Flash (ignorer l'EEPROM)
greenup-flash backup --port /dev/ttyUSB0 --no-eeprom

# Restaurer une sauvegarde EEPROM 4 Ko (mode normal ou --rescue au démarrage à froid)
greenup-flash restore-eeprom ./backups/backup_011902_YYYYMMDD_HHMMSS.eeprom.hex --port /dev/ttyUSB0
greenup-flash restore-eeprom ./backups/backup_011902_YYYYMMDD_HHMMSS.eeprom.hex --port /dev/ttyUSB0 --rescue

# Installer le firmware custom (pipeline guidé, confirmation avant écriture)
greenup-flash install-custom --port /dev/ttyUSB0

# Restaurer l'une de vos propres sauvegardes
greenup-flash flash ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port /dev/ttyUSB0

# Récupération d'urgence d'une borne bloquée (couper/remettre le disjoncteur à l'invite)
greenup-flash rescue ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port /dev/ttyUSB0

# Vérifier ou installer la dernière version de greenup-flash
greenup-flash self-update --check
greenup-flash self-update

# Opérations hors-ligne (aucune borne nécessaire)
greenup-flash update FirmwareBoardA-V01_18_10.hex FirmwareBoardA-V01_19_02.hex
greenup-flash patch  FirmwareBoardA-V01_19_02.hex patched_v00_11_92.hex
```

---

## ↩️ Comment revenir en arrière

L'installation du firmware custom n'est **jamais à sens unique**. Dans tous les cas, `greenup-flash` permet de revenir à votre état initial :

- **Restaurer votre sauvegarde :** chaque `install-custom` (et chaque `backup`) enregistre d'abord le firmware d'origine de votre borne dans `./backups/`. Vous pouvez le re-flasher à tout moment avec l'assistant (*Flasher un firmware autorisé*) ou via `greenup-flash flash <votre_sauvegarde.hex>`.
- **Rétrograder vers une version officielle :** `greenup-flash` peut flasher toute version officielle Legrand connue (à condition de disposer de son fichier `.hex`), ce qui permet de monter ou descendre librement entre les versions officielles.
- **Les outils Legrand peuvent toujours flasher par-dessus :** le numéro de version custom (`V00.11.92`) a été **volontairement choisi inférieur à toutes les versions officielles**. Ainsi, les logiciels officiels Legrand — l'application Bluetooth **EV Charge** comme le logiciel **KitCom** — considèrent toujours une mise à jour officielle comme plus récente et restent capables de flasher par-dessus le firmware custom.

---

## 🛠️ Développement

Pour les contributeurs et toute personne souhaitant compiler depuis les sources.

### Prérequis

- **Rust** (édition 2024, `rustc >= 1.85`)
- **`avrdude` >= 6.3** dans le `PATH` (ou fourni via `--avrdude-path`) pour dialoguer avec une vraie borne
- Les crates protocolaires (`greenup-protocol`, `greenup-driver`) sont récupérées automatiquement par Cargo depuis [`BolzaW/greenup-link`](https://github.com/BolzaW/greenup-link) (`v2.4.0`).

### Compiler & exécuter

```bash
# Build debug et lancement de l'assistant
cargo run

# Lancer une sous-commande depuis les sources
cargo run -- info --port /dev/ttyUSB0

# Build release optimisé
cargo build --release
```

### Cross-compilation pour Raspberry Pi (`aarch64`)

```bash
rustup target add aarch64-unknown-linux-gnu
cargo build --release --target aarch64-unknown-linux-gnu
```
La configuration de l'éditeur de liens se trouve dans [`.cargo/config.toml`](.cargo/config.toml). Les binaires officiels des releases (Linux x86_64 / aarch64 / ARMv7 legacy, Windows x64 / x86) sont construits par le workflow GitHub Actions [`release.yml`](.github/workflows/release.yml) lors de la publication d'un tag `v*`.

### Tests & contrôles qualité

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```
Les mêmes trois contrôles sont exécutés à chaque push et pull request via [`ci.yml`](.github/workflows/ci.yml).

---

## 🔍 Audit de sécurité & Transparence du patch (`V01.19.02` → `V00.11.92`)

Il est légitime de ne pas vouloir flasher des octets opaques sur une borne 230 V / 32 A. L'intégralité du patch custom est documentée et vérifiable indépendamment :

- **97,42 % intact :** Sur les `147 602` octets du firmware officiel `V01.19.02`, **`143 791` octets restent 100 % identiques** — incluant toutes les protections électriques (machine d'état CP/PP IEC 61851-1, pilotage contacteur, détections surintensité/terre, sondes thermiques, watchdog et bootloader STK500v2 `>= 0x3E000`).
- **Présentation des fonctionnalités (EN) :** [`docs/patches/v01_19_02_to_v00_11_92/FEATURES.md`](docs/patches/v01_19_02_to_v00_11_92/FEATURES.md) (guide fonctionnel : `About?`, `TICInfo?` avec purge SRAM sur perte de signal 30 s, `TICMode:0..4`, consigne `0,1 A`, isolation SRAM et correctif TIC Standard).
- **Fiche d'audit complète (EN) :** [`docs/patches/v01_19_02_to_v00_11_92/AUDIT.md`](docs/patches/v01_19_02_to_v00_11_92/AUDIT.md) (empreintes SHA-256, zones intactes, flags `avr-gcc` et commandes `avr-objdump` pour vérifier soi-même).
- **Cartographie des hooks (EN) :** [`docs/patches/v01_19_02_to_v00_11_92/snippets/hooks_map.md`](docs/patches/v01_19_02_to_v00_11_92/snippets/hooks_map.md) (les 82 segments du JSON expliqués un par un).
- **Code source C++ exact :** [`tic_patch.cpp`](custom_firmware/patches/v01_19_02_to_v00_11_92/src/tic_patch.cpp), [`custom_commands.cpp`](custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp), [`custom_state.h`](custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_state.h).
- **Pipeline de build de firmware custom (Avancé / Développeurs, EN) :** [`custom_firmware/`](custom_firmware/README.md) contient l'ensemble de la chaîne Python + `avr-gcc` permettant de recompiler et d'auditer localement le firmware custom à partir de votre propre `.hex` officiel (ou de créer votre propre variante).

---

## 🧩 Écosystème

- **`greenup-flash`** *(ce dépôt)* : Utilitaire de sauvegarde, patch sans binaire propriétaire et flashage sécurisé. Il est totalement indépendant et **n'a pas besoin de `greenup-link`** pour fonctionner.
- **[`greenup-link`](https://github.com/BolzaW/greenup-link)** : Passerelle de supervision sur Raspberry Pi (API REST, MQTT, EVCC, Home Assistant).

> [!NOTE]
> **À propos de `greenup-link` :** pour exploiter pleinement le firmware custom (consigne de courant au `0,1 A`, télémétrie TIC Linky, `TICMode`, etc.), `greenup-link` est recommandé. Il reste **entièrement optionnel** : le firmware custom est parfaitement autonome et rétro-compatible avec les logiciels officiels Legrand.

---

## ⚖️ Mentions légales & Marques

- **Indépendance & Marques déposées :** Ce projet est un outil open-source indépendant, **non affilié à, non soutenu par, et non approuvé par le groupe Legrand**. Les noms **Legrand®** et **Green'up™** sont des marques déposées de leurs propriétaires respectifs, citées exclusivement à titre de compatibilité matérielle.
- **Cadre légal :** Ce projet est développé et partagé à des fins d'étude, d'interopérabilité et de correction d'erreurs sur des équipements légitimement acquis par leurs propriétaires, dans le cadre de la **directive européenne 2009/24/CE** (et des articles L.122-6-1 et suivants du Code de la propriété intellectuelle).
