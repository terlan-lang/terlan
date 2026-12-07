#!/usr/bin/env bash

publish_authority_pair() {
    local phase=$1
    local name=$2
    local reference="$ROOT/target/quality/self-host/evidence/$phase/reference/$name.evidence"
    local candidate="$ROOT/target/quality/self-host/evidence/$phase/candidate/$name.evidence"
    local reference_tmp="$reference.tmp.$$"
    local candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$PUBLISH/production/stage1/$name.evidence" "$reference_tmp"
    cp "$PUBLISH/production/stage2/$name.evidence" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
}

publish_actor_identity_artifact() {
    local stage=$1
    local source="$PUBLISH/$stage/application.o"
    local artifact="$ROOT/target/quality/self-host/evidence/phase8/$stage-actor.artifact"
    local identity="$ROOT/target/quality/self-host/evidence/phase8/$stage-actor.identity"
    local artifact_tmp="$artifact.tmp.$$"
    local identity_tmp="$identity.tmp.$$"
    cp "$source" "$artifact_tmp"
    sha256sum "$source" | awk '{print $1}' > "$identity_tmp"
    mv "$artifact_tmp" "$artifact"
    mv "$identity_tmp" "$identity"
}
