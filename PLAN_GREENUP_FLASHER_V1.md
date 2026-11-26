# Plan de développement — `greenup-flasher` (V1)

## 1. Objectif & Feuille de route globale

**Objectif :** Fournir un utilitaire CLI autonome, multiplateforme (Windows, Linux, macOS / ARM) écrit en **Rust**, permettant à n'importe quel utilisateur (avec ou sans KitCom Raspberry Pi) de sauvegarder, patcher et flasher le firmware de la carte de puissance ATmega2560 des bornes Legrand Green'up Premium **sans jamais distribuer de binaire propriétaire Legrand**.

| Version | Périmètre |
| :--- | :--- |
| **V1** | CLI Rust multiplateforme (`greenup-flash`) utilisable soit en **mode assistant interactif guidé** (lancement sans argument, menus à choix multiples style Clonezilla), soit en **mode ligne de commande directe**, avec `avrdude`, backup automatique via bootloader, calcul `UpdateAuth:`, patch en mémoire vérifié par SHA-256 et flash vérifié. |
| **V1.x** | Ajout d'une option expérimentale `--native-stk500` implémentant STK500v2 directement en Rust (sur `serialport`) pour supprimer à terme la dépendance à `avrdude`. |
| **V2** | Support du flash sans fil via **Bluetooth Low Energy (BLE)** à travers le module u-blox NINA-B112 de la borne. |

---

## 2. Découpage technique en 2 briques

### Brique 1 — Exportateur de patch dans `greenup-heart-custom`
Création d'un script `tools/export_patch.py` comparant le firmware officiel Legrand (`FirmwareBoardA-V01;19;02.hex`) et le firmware compilé (`build/greenup_heart.hex`) pour produire un manifeste de patch autonome (par ex. `patch_v01_19_02_to_v00_11_90.json`) ne contenant **aucun octet propriétaire Legrand** :

- `source_version` : `"011902"`
- `source_size` : `0x24092` (147 602 octets)
- `source_sha256` : empreinte SHA-256 exacte de la plage `[0x00000 .. 0x24092]` officielle
- `target_version` : `"001190"`
- `target_size` : taille finale du binaire patché
- `target_sha256` : empreinte SHA-256 exacte attendue après application du patch
- `segments` : liste des segments modifiés ou ajoutés `(offset, bytes)` (les hooks chirurgicaux, `.patched_tic`, version `001190`, et `.custom_text`).

> Ce format multi-cibles permet d'embarquer ultérieurement d'autres patchs (par ex. `V01.17.77` ou futures évolutions `V00.11.91`).

### Brique 2 — Projet Rust indépendant `greenup-flasher`
Nouveau dépôt/workspace Rust réutilisant directement les briques déjà développées pour `greenup-link` :
- **Crates réutilisées :** `greenup-protocol` et `greenup-driver` (via dépendance Git ou chemin local) pour le dialogue série `115200 8N1`, la détection de port et le parsing des réponses.
- **Crates complémentaires :**
  - `clap` (interface CLI, sous-commande optionnelle pour basculer vers le mode interactif),
  - `dialoguer` (menus à choix multiples, sélections de port/fichiers et confirmations style Clonezilla, compatible Windows/Linux/macOS/SSH),
  - `sha2` (contrôle SHA-256 pré-patch et post-patch),
  - `ihex` (lecture, décodage et génération Intel HEX),
  - `serde` / `serde_json` (désérialisation des manifestes de patch),
  - `chrono` (horodatage des fichiers de sauvegarde),
  - `indicatif` / logs propres (affichage de progression).
- **Inclusion statique des patchs :** les fichiers `.json` générés par `export_patch.py` sont intégrés directement dans le binaire final via `include_bytes!()`.

---

## 3. Interface Utilisateur : Mode Interactif & Mode CLI (V1)

### 3.1 Mode Assistant Interactif (lancement sans argument)

Lorsque l'utilisateur lance `greenup-flash` sans aucune option (ou par **double-clic sur `greenup-flash.exe`** sous Windows), le programme démarre un **assistant guidé à menus à choix multiples** (navigation flèches ↑/↓ + Entrée, inspiré de Clonezilla) :

1. **Écran d'accueil & sécurité** : affiche la version de l'outil, les patchs embarqués disponibles et un rappel visuel (*« Débranchez tout véhicule avant de continuer »*).
2. **Menu principal** :
   - `Mettre à jour / Patcher ma borne (Recommandé)` → lance le pipeline `flash` guidé
   - `Diagnostiquer ma borne` → lance `info`
   - `Sauvegarder le firmware actuel` → lance `backup`
   - `Restaurer une sauvegarde existante` → lance `restore`
   - `Patcher un fichier .hex hors-ligne` → lance `patch-only`
   - `Quitter`
3. **Sélection assistée du port série** : liste automatiquement les ports série détectés (avec description USB/fabricant si disponible) + option *« Rafraîchir la liste »* et *« Saisir manuellement »*.
4. **Sélection assistée des fichiers** : pour `restore` (ou pour fournir le backup d'origine lors d'une mise à jour `001190` → `00119x`), l'assistant liste directement les fichiers `.hex` trouvés dans `./backups/` sous forme de menu à choix multiple (avec option de saisie d'un autre chemin).
5. **Récapitulatif & confirmation explicite** : avant toute écriture en Flash, affiche un résumé clair (port, version actuelle → version cible, emplacement de la sauvegarde) et demande une confirmation (`Oui / Non`).
6. **Internationalisation Français / Anglais (i18n)** :
   - Tous les textes de l'interface (menus interactifs, messages guidés, avertissements sécurité) sont externalisés dans des fichiers dédiés (`locales/fr.json` et `locales/en.json`, embarqués statiquement dans le binaire via `include_str!()` et validés par struct typée + tests unitaires, sans aucune dépendance externe supplémentaire).
   - **Choix de la langue** :
     - Option CLI globale `--lang <fr|en>` (ex. `greenup-flash --lang en`),
     - Entrée dédiée `Langue / Language (FR / EN)` directement dans le menu principal de l'assistant interactif permettant de basculer à chaud,
     - Détection automatique de la langue du système (`LANG` / locale OS) par défaut avec repli sur l'anglais (`en`) ou le français (`fr`).
7. **Ergonomie terminal** :
   - En fin d'opération, retour au menu principal ou attente d'une touche (*« Appuyez sur Entrée pour quitter »*) afin que la fenêtre console ne se ferme pas instantanément après un double-clic sous Windows.
   - Détection automatique de terminal interactif (`IsTerminal`) : si stdin n'est pas un TTY (ex. script/CI sans argument), affiche l'aide CLI et quitte proprement sans bloquer.

### 3.2 Mode CLI direct (utilisateurs avancés & scripts)

Toutes les fonctionnalités restent directement invocables par sous-commandes et options :

```text
greenup-flash [COMMAND] [OPTIONS]
```

| Commande | Options principales | Rôle |
| :--- | :--- | :--- |
| **`info`** | `--port <PORT>` | Détecte la borne, lit `Ver?`, `HW?`, la référence produit et l'état (`State?`), puis indique si un patch compatible est disponible. |
| **`backup`** | `--port <PORT>` `--out <FILE>` `--avrdude-path <PATH>` | Passe en bootloader, lit la Flash via `avrdude`, sauvegarde `./backups/backup_<VER>_<YYYYMMDD_HHMMSS>.hex` et affiche son SHA-256. |
| **`flash`** | `--port <PORT>` `--input-hex <FILE>` `--avrdude-path <PATH>` | Pipeline complet automatisé : pré-checks → backup Flash (ou lecture `--input-hex`) → contrôle SHA-256 → patch en mémoire → contrôle SHA-256 cible → flash + vérification `avrdude` → contrôle post-reboot. |
| **`restore`** | `<BACKUP.HEX>` `--port <PORT>` `--avrdude-path <PATH>` | Restaure un firmware d'origine sauvegardé (validation Intel HEX + entrée bootloader + écriture et vérification `avrdude`). |
| **`patch-only`** | `<IN.HEX> <OUT.HEX>` | Applique le patch hors-ligne sur un `.hex` stock sans borne connectée (pratique pour CI, pros ou préparation). |

---

## 4. Séquence détaillée de la commande `flash`

### Étape 1 — Pré-checks
1. Vérifie la disponibilité d'`avrdude` (`avrdude -?`, recherche à côté de l'exécutable sous Windows, dans le `PATH`, ou via `--avrdude-path`).
2. Ouvre le port série (`115200 8N1`) et vérifie la communication (`ping` → `pong`).
3. Vérifie que la borne est au repos complet (**`State:A` obligatoire** — refus catégorique si un véhicule est branché ou en charge).
4. Interroge les identifiants matériels/logiciels nécessaires à `UpdateAuth:` (`Conf`, `FW`, `HW`, `ModuleIdA`, `ModuleIdB`) et identifie la version actuelle du firmware.

### Étape 2 — Entrée en bootloader (phase Backup)
1. Calcule le code `UpdateAuth:` selon la permutation officielle Legrand (CRC-16 sur `Conf`, `FW`, `HW`, `ModuleIdA`, `ModuleIdB`) ou envoie un code à 5 chiffres (ex. `UpdateAuth:12345`) si la borne exécute déjà le firmware custom `001190`.
2. Envoie `UpdateAuth:<code>` et attend `UpdateCodeOK`.
3. Envoie la commande de bascule vers le bootloader, puis **ferme immédiatement le port série** côté Rust pour libérer le descripteur OS (Windows/Linux) avant l'invocation d'`avrdude`.

### Étape 3 — Dump Flash & Patch en mémoire
1. Lance `avrdude` en lecture Flash :
   ```bash
   avrdude -p m2560 -c wiring -P <port> -b 115200 -D -U flash:r:<backup_path>:i
   ```
   *(Validé car la lecture Flash via bootloader STK500v2 n'est pas verrouillée par lock-bit sur les cartes Legrand.)*
2. Si `--input-hex` est fourni, saute le dump (ou conserve le backup de sécurité) et charge le fichier source spécifié.
3. Décode l'Intel HEX en buffer linéaire `[0x00000 .. source_size]` et vérifie le **SHA-256 source** :
   - En cas de non-concordance avec un manifeste connu → **arrêt immédiat sans aucune écriture**.
4. Applique les segments du patch en mémoire et vérifie le **SHA-256 cible** (`target_sha256`).
5. Écrit l'image patchée finale dans un fichier `.hex` temporaire.

### Étape 4 — Flash & Vérification
1. Après la phase de lecture, `avrdude` quitte le bootloader et l'ATmega redémarre : le flasher attend le retour de la borne (~3 s), rouvre le port série et **re-déclenche proprement `UpdateAuth:`** avant la phase d'écriture, puis referme le port.
2. Lance `avrdude` en écriture + vérification automatique :
   ```bash
   avrdude -p m2560 -c wiring -P <port> -b 115200 -D -U flash:w:<patched_temp.hex>:i
   ```
3. Vérifie que `exit_code == 0` **et** que la sortie contient bien la confirmation de relecture (`verified`).

### Étape 5 — Validation post-flash
1. Attend ~3 s le redémarrage du firmware patché.
2. Rouvre le port série, interroge `Ver?`, `About?` et `TICMode?`.
3. Affiche un résumé clair à l'utilisateur (chemin du backup conservé, version active `V00.11.90`, mode TIC actif).

---

## 5. Garde-fous & Sécurité

- **Blocage hors repos :** refus strict si l'état n'est pas `State:A` (rappel visuel de débrancher tout véhicule avant flash).
- **Backup horodaté non destructif :** chaque exécution crée un nouveau fichier dans `./backups/` sans jamais écraser une sauvegarde précédente.
- **Double verrou SHA-256 :** contrôle cryptographique avant patch (certifie le firmware officiel exact) **et** après patch en mémoire (garantit l'intégrité binaire avant écriture Flash).
- **Mise à jour d'une borne déjà patchée (`001190` → `00119x`) :** comme la Flash déjà patchée ne correspond plus au SHA-256 stock, l'outil le détecte clairement et invite l'utilisateur à fournir son backup d'origine via `--input-hex ./backups/backup_011902_....hex`.
- **Filet de sécurité constructeur natif :** le firmware custom portant la version `V00.11.90` (`< 01.19.02`), même sans backup sous la main, un utilisateur peut toujours restaurer le firmware officiel Legrand depuis l'application mobile Bluetooth Legrand.

---

## 6. Build multiplateforme & Packaging (CI GitHub Actions)

| Plateforme | Target Rust | Packaging distribué |
| :--- | :--- | :--- |
| **Windows x64** | `x86_64-pc-windows-msvc` | Archive `.zip` contenant `greenup-flasher.exe` + `avrdude.exe` + `avrdude.conf` + licence GPLv2 d'`avrdude` + `README.txt`. |
| **Linux x86_64** | `x86_64-unknown-linux-gnu` | Binaire standalone (prérequis : `sudo apt install avrdude`). |
| **Raspberry Pi 64-bit** | `aarch64-unknown-linux-gnu` | Binaire standalone via `cargo-zigbuild` (prérequis : `avrdude`). |
| **Raspberry Pi Legacy 32-bit** | `armv7-unknown-linux-gnueabihf.2.24` | Binaire standalone via `cargo-zigbuild` (compatible image Legrand Stretch). |
| **macOS Apple Silicon** | `aarch64-apple-darwin` | Binaire standalone (prérequis : `brew install avrdude`). |

---

## 7. Ordre d'exécution recommandé

> **Environnement de développement :** sous Windows, la compilation, les tests et la cross-compilation sont exécutés via **WSL (Ubuntu)** (comme pour `greenup-link`), où la toolchain Rust, `avrdude` et `aarch64-linux-gnu-gcc` sont déjà installés.

1. **Étape 1 (dans `greenup-heart-custom`) :** *(Terminée)*
   - Créer `tools/export_patch.py`.
   - Vérifier que l'application du patch exporté sur `FirmwareBoardA-V01;19;02.hex` reproduit **octet pour octet** le même SHA-256 que `build/greenup_heart.hex`.
2. **Étape 2 (dépôt `greenup-flash`) :**
   - Initialiser le dépôt et la CLI Rust (`clap`, `greenup-protocol`, `greenup-driver`). *(Fait)*
   - Implémenter `patch-only` et valider la reconstruction Intel HEX + double SHA-256 en Rust.
   - Implémenter et valider le calcul `UpdateAuth:` sur borne réelle.
   - Implémenter les sous-commandes `info`, `backup`, `flash` et `restore`.
   - Ajouter le **mode assistant interactif** (lancement sans argument, menus à choix multiples `dialoguer` s'appuyant directement sur les mêmes fonctions métier que les sous-commandes CLI). *(Fait)*
   - Ajouter le **support bilingue Français / Anglais (i18n)** (`locales/fr.json`, `locales/en.json`, option `--lang fr|en` et entrée de bascule dans le menu principal).
   - Configurer le workflow GitHub Actions pour les builds multiplateformes.
