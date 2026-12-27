#!/usr/bin/env bash
# ==============================================================================
# Green'Up Flash - Interactive Release & Version Bump Script (Bash / WSL)
# ==============================================================================
# Usage: ./scripts/release.sh
# ==============================================================================

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

CYAN='\033[0;36m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
GRAY='\033[0;90m'
BOLD='\033[1m'
NC='\033[0m'

write_header() {
    echo ""
    echo -e "${CYAN}==========================================================${NC}"
    echo -e "${CYAN}  $1${NC}"
    echo -e "${CYAN}==========================================================${NC}"
    echo ""
}

get_current_cargo_version() {
    local ver
    ver=$(grep -m1 -E '^version\s*=\s*"[^"]+"' "$REPO_ROOT/Cargo.toml" | sed -E 's/^version\s*=\s*"([^"]+)".*/\1/')
    if [[ -z "$ver" ]]; then
        echo -e "${RED}Unable to read version from Cargo.toml${NC}" >&2
        exit 1
    fi
    echo "$ver"
}

set_project_version() {
    local new_ver="$1"

    # 1. Update root Cargo.toml
    sed -i -E "0,/^version\s*=\s*\"[^\"]+\"/s//version = \"${new_ver}\"/" "$REPO_ROOT/Cargo.toml"

    # 2. Update greenup-flash package in Cargo.lock
    if [[ -f "$REPO_ROOT/Cargo.lock" ]]; then
        python3 - "$REPO_ROOT/Cargo.lock" "$new_ver" <<'PYEOF'
import re, sys
path, new_ver = sys.argv[1], sys.argv[2]
with open(path, "r", encoding="utf-8") as f:
    content = f.read()
content = re.sub(
    r'(?m)(name\s*=\s*"greenup-flash"\r?\nversion\s*=\s*)"[^"]+"',
    rf'\g<1>"{new_ver}"',
    content,
)
with open(path, "w", encoding="utf-8", newline="\n") as f:
    f.write(content)
PYEOF
    fi
}

write_header "Green'Up Flash - GitHub Release Assistant"

CURRENT_BRANCH="$(git rev-parse --abbrev-ref HEAD)"
CURRENT_VERSION="$(get_current_cargo_version)"
DEFAULT_RELEASE_VERSION="${CURRENT_VERSION%%-dev*}"

echo -e "Current branch : ${YELLOW}${CURRENT_BRANCH}${NC}"
echo -e "Current version: ${YELLOW}${CURRENT_VERSION}${NC}"
echo ""

if [[ -n "$(git status --porcelain)" ]]; then
    echo -e "${YELLOW}⚠️  Warning: Working tree contains uncommitted changes:${NC}"
    git status --short
    echo ""
    read -r -p "Do you want to continue anyway? [y/N] " CONTINUE_DIRTY
    if [[ ! "$CONTINUE_DIRTY" =~ ^[yY]$ ]]; then
        echo -e "${RED}Aborted. Please commit or stash your changes first.${NC}"
        exit 1
    fi
    echo ""
fi

# ------------------------------------------------------------------------------
# 1) Ask which version to release
# ------------------------------------------------------------------------------
read -r -p "1) Which version do you want to release? (Press Enter for '$DEFAULT_RELEASE_VERSION') " INPUT_VERSION
if [[ -z "${INPUT_VERSION// }" ]]; then
    RELEASE_VERSION="$DEFAULT_RELEASE_VERSION"
else
    RELEASE_VERSION="${INPUT_VERSION#"${INPUT_VERSION%%[![:space:]]*}"}"
    RELEASE_VERSION="${RELEASE_VERSION%"${RELEASE_VERSION##*[![:space:]]}"}"
    RELEASE_VERSION="${RELEASE_VERSION#[vV]}"
fi

if [[ ! "$RELEASE_VERSION" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    echo -e "${RED}❌ Error: Invalid version format '$RELEASE_VERSION'. Expected: X.Y.Z (e.g. 1.0.0)${NC}"
    exit 1
fi

MAJOR="${BASH_REMATCH[1]}"
MINOR="${BASH_REMATCH[2]}"
PATCH="${BASH_REMATCH[3]}"

# ------------------------------------------------------------------------------
# 2) Confirm tag name
# ------------------------------------------------------------------------------
DEFAULT_TAG="v${RELEASE_VERSION}"
read -r -p "2) Confirm tag name '$DEFAULT_TAG'? ([Y/n] or enter a custom tag) " CONFIRM_TAG

if [[ -z "${CONFIRM_TAG// }" || "$CONFIRM_TAG" =~ ^[yY]$ ]]; then
    TAG_NAME="$DEFAULT_TAG"
elif [[ "$CONFIRM_TAG" =~ ^[nN]$ ]]; then
    read -r -p "   Enter desired tag name (e.g. v$RELEASE_VERSION): " CUSTOM_TAG
    if [[ -z "${CUSTOM_TAG// }" ]]; then
        echo -e "${RED}❌ Aborted: No tag name provided.${NC}"
        exit 1
    fi
    TAG_NAME="${CUSTOM_TAG}"
else
    TAG_NAME="${CONFIRM_TAG}"
fi

if [[ -n "$(git tag -l "$TAG_NAME")" ]]; then
    echo -e "${RED}❌ Error: Tag '$TAG_NAME' already exists locally!${NC}"
    echo -e "${YELLOW}   Delete it with 'git tag -d $TAG_NAME' if you want to recreate it.${NC}"
    exit 1
fi

# ------------------------------------------------------------------------------
# 3 & 4) Update project version to release version & create Git tag
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}3) Updating project version to '$RELEASE_VERSION'...${NC}"
set_project_version "$RELEASE_VERSION"

RELEASE_COMMIT_CREATED=false
if [[ -n "$(git status --porcelain Cargo.toml Cargo.lock)" ]]; then
    git add Cargo.toml Cargo.lock
    git commit -m "chore(release): prepare $TAG_NAME"
    RELEASE_COMMIT_CREATED=true
    echo -e "${GREEN}   -> Release commit created (version $RELEASE_VERSION).${NC}"
else
    echo -e "${GREEN}   -> Cargo.toml is already at version $RELEASE_VERSION (no commit needed).${NC}"
fi

echo -e "${CYAN}4) Creating Git tag '$TAG_NAME'...${NC}"
git tag -a "$TAG_NAME" -m "Release $TAG_NAME"
echo -e "${GREEN}   -> Tag '$TAG_NAME' created locally on $(git rev-parse --short HEAD).${NC}"

NEXT_MINOR=$((MINOR + 1))
NEXT_DEV_VERSION="${MAJOR}.${NEXT_MINOR}.0-dev"

# ------------------------------------------------------------------------------
# 5) Ask confirmation to publish release on GitHub
# ------------------------------------------------------------------------------
echo ""
echo -e "${GRAY}----------------------------------------------------------${NC}"
echo -e "${BOLD}  Summary before publishing to GitHub:${NC}"
echo -e "  • Release version     : ${GREEN}${RELEASE_VERSION}${NC}"
echo -e "  • Git tag             : ${GREEN}${TAG_NAME}${NC}"
echo -e "  • Branch              : ${YELLOW}${CURRENT_BRANCH}${NC}"
echo -e "  • Next dev version    : ${CYAN}${NEXT_DEV_VERSION}${NC}"
echo -e "${GRAY}----------------------------------------------------------${NC}"
echo ""

read -r -p "5) Confirm GitHub release publication (push commit and tag '$TAG_NAME')? [y/N] " CONFIRM_PUSH
if [[ ! "$CONFIRM_PUSH" =~ ^[yY]$ ]]; then
    echo ""
    echo -e "${YELLOW}⏪ Cancellation requested: cleaning up local tag...${NC}"
    git tag -d "$TAG_NAME" >/dev/null
    if [[ "$RELEASE_COMMIT_CREATED" == true ]]; then
        git reset --mixed HEAD~1 >/dev/null
        git checkout HEAD -- Cargo.toml Cargo.lock >/dev/null
        echo -e "${YELLOW}   -> Release commit reverted (back to $CURRENT_VERSION).${NC}"
    fi
    echo -e "${RED}Aborted cleanly. No changes were pushed to GitHub.${NC}"
    exit 0
fi

# ------------------------------------------------------------------------------
# 6) Push release version and tag to GitHub
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}6) Pushing branch '$CURRENT_BRANCH' and tag '$TAG_NAME' to GitHub...${NC}"
git push origin "$CURRENT_BRANCH"
git push origin "$TAG_NAME"
echo -e "${GREEN}   -> Tag '$TAG_NAME' pushed! GitHub Actions workflow has been triggered.${NC}"

# ------------------------------------------------------------------------------
# 7) Increment minor version (2nd digit) with -dev suffix and commit
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}7) Bumping project to next development version: '$NEXT_DEV_VERSION'...${NC}"
set_project_version "$NEXT_DEV_VERSION"

git add Cargo.toml Cargo.lock
git commit -m "chore: bump version to $NEXT_DEV_VERSION"
echo -e "${GREEN}   -> Commit created for '$NEXT_DEV_VERSION'.${NC}"

# ------------------------------------------------------------------------------
# 8) Push new -dev version to GitHub
# ------------------------------------------------------------------------------
echo ""
echo -e "${CYAN}8) Pushing new version '$NEXT_DEV_VERSION' to GitHub...${NC}"
git push origin "$CURRENT_BRANCH"

write_header "🎉 Operation completed successfully!"
echo -e "  • Published release : ${GREEN}${TAG_NAME} (v${RELEASE_VERSION})${NC}"
echo -e "  • Branch ${CURRENT_BRANCH}       : ${CYAN}${NEXT_DEV_VERSION}${NC}"
echo -e "  • CI build tracking : ${YELLOW}https://github.com/BolzaW/greenup-flash/actions${NC}"
echo ""
