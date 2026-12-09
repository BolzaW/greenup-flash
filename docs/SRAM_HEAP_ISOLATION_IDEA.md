# Idée d'évolution — Isolation matérielle du Heap et de la SRAM custom (2 octets)

> Piste de durcissement pour une future révision du patch custom (ex. `V00.11.91`), sans toucher aux `String` du firmware d'origine.

---

## 1. Constat actuel (`V00.11.90`)

Sur l'ATmega2560 (`8 192` octets de SRAM : `0x0200`–`0x21FF`) :
- `.data` + `.bss` d'origine occupent `0x0200`–`0x1397` (`4 504` octets).
- Les variables custom (`custom_state.h`, `102` octets, sans aucune allocation dynamique) sont placées en `0x1A00`–`0x1A65`, **au milieu** de la zone libre `0x1398`–`0x21FF` partagée entre le heap `malloc()` et la pile (`SP`).

```text
0x0200 .. 0x1397 : .data + .bss d'origine      (4 504 o)
0x1398 .. 0x19FF : Heap (monte ->)              (1 640 o avant nos variables)
0x1A00 .. 0x1A65 : Variables custom             (  102 o — invisible pour malloc())
0x1A66 .. 0x21FF : Pile (<- descend depuis 21FF)(1 946 o)
```

Si une fragmentation des `String` d'origine sur plusieurs semaines faisait dépasser `0x1A00` au heap, `malloc()` pourrait écraser la zone custom.

---

## 2. Solution chirurgicale proposée (2 octets dans `.data`)

Les variables internes de l'allocateur `avr-libc` sont initialisées en `.data` dans `V01.19.02` :
- SRAM `0x032B:0x032C` (Flash `0x23827`) : `__malloc_heap_end = 0x0000`
- **SRAM `0x032D:0x032E` (Flash `0x23829`) : `__malloc_heap_start = 0x1398`** (`98 13` en little-endian)
- SRAM `0x032F:0x0330` (Flash `0x2382B`) : `__malloc_margin = 0x0080` (`128` octets)

### Modifications requises
1. **Déplacer les variables custom (`custom_state.h`) juste après `.bss` :**
   - Plage réservée : **`0x1398`–`0x13FF`** (`104` octets).
2. **Décaler `__malloc_heap_start` via un `byte_patch` de 2 octets dans `patch.json` :**
   - À l'adresse Flash **`0x23829`**, remplacer `98 13` (`0x1398`) par **`00 14`** (`0x1400`).

---

## 3. Résultat en SRAM

```text
0x0200 .. 0x1397 : .data + .bss d'origine       (4 504 o)
0x1398 .. 0x13FF : Variables custom             (  104 o — hors heap & hors pile)
0x1400 .. 0x21FF : Heap + Pile 100 % contigus   (3 584 o gérés proprement par avr-libc)
```

* **0 % de risque de collision** avec `malloc()` (le heap démarre officiellement à `0x1400`).
* **Marge pile + heap maximisée** (`3 584` octets d'un seul tenant avec `__malloc_margin = 128` respecté par `avr-libc`).
* **Impact minimal :** +2 octets seulement dans le manifeste JSON de patch, sans réécrire les `String` du firmware d'origine.
