# ADR-105: Releases go to Google Play from CI

Status: **accepted** 2026-12-28 (owner). Русская версия: [105-google-play-upload.ru.md](105-google-play-upload.ru.md). Builds on [ADR-016](016-rsa-release-key.md).

## Context

After each release the owner downloads the AAB and uploads it to the Play Console by hand, with the release notes. Google has an API for this, the Google Play Developer API: it takes the bundle, the notes and the track, and applies them together.

The API needs a Google account that may release the app. What CI can do, someone who takes over CI can do too, so this is a security decision.

## Decision

### 1. A workflow of its own, after the release is public

`.github/workflows/play.yml` runs when a GitHub release is published, on its tag. It builds nothing. It downloads the AAB of that release, checks it against `SHA256SUMS` and checks its attestation: built by `release.yml`, from this tag. Then `scripts/play-upload.sh` sends it to the production track with `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt` as the notes. The signing key is not used here.

By hand it runs on a tag, as a draft unless told otherwise: `gh workflow run play.yml --ref v0.102.0 -f status=draft`.

### 2. The owner approves every upload

The job uses the GitHub environment `google-play`: the owner as required reviewer, tags `v*` only, administrators cannot skip the rule. Without the approval the job gets no access to Google.

### 3. No stored key

GitHub proves to Google which repository, environment and tag a job runs for (Workload Identity Federation), and gets a token for 20 minutes, only for the Android Publisher API. There is no key file to leak. Google checks three things: the number of the repository (a name can be taken over, a number cannot), the environment and that it is a `v*` tag.

The Google service account has no roles in Google Cloud. In the Play Console it may release termchat.app, and nothing else: no finances, no other apps, no users.

### 4. All or nothing

Google applies the changes at the last request. A failure before it changes nothing, and the job can run again. A bundle that is there already, after a draft, is used only if its SHA-256 is the same.

## What it does not solve

- Whoever controls the owner's GitHub account can approve the job. They still need a file signed with our release key and attested by `release.yml`; with the account they could reach that key through a changed workflow, as they can today. New is that they no longer need the Google account for Play.
- Google's review stays. If an earlier release is still in review, Google cancels that review and starts with the new one. Other changes waiting in the Play Console go to review with it.
- A change made in the Play Console while the job runs makes it fail. Run it again.
- The Google documents we read do not say in so many words that this API takes keyless sign-in. It is an ordinary service account token, so it should. The first run, a draft, shows it.

## Not chosen

- **A service account key in GitHub secrets.** Simpler to set up, valid until someone revokes it, and a leak would not show. If keyless sign-in does not work, this comes back to the owner, not in by itself.
- **A ready-made upload action or fastlane.** More code of others next to the token. The script is about 60 lines of `curl` and `jq`. Google's own `auth` action is the one new dependency, pinned by its commit.
- **Upload from the owner's Mac.** Needs a key or a sign-in there.
- **Upload without approval.** One press is a small price for a release that cannot be taken back.

## Setup, once, by the owner

In [Cloud Shell](https://shell.cloud.google.com), nothing to install. The project ID must be free in all of Google Cloud, so change it if it is taken.

```sh
P=termchat-play
gcloud projects create $P
gcloud services enable androidpublisher.googleapis.com iamcredentials.googleapis.com sts.googleapis.com --project=$P
gcloud iam service-accounts create play-upload --project=$P
gcloud iam workload-identity-pools create github --project=$P --location=global
gcloud iam workload-identity-pools providers create-oidc termchat --project=$P --location=global \
  --workload-identity-pool=github --issuer-uri=https://token.actions.githubusercontent.com \
  --attribute-mapping="google.subject=assertion.sub,attribute.repository_id=assertion.repository_id" \
  --attribute-condition="assertion.repository_id == '1420427181' && assertion.environment == 'google-play' && assertion.ref.startsWith('refs/tags/v')"
N=$(gcloud projects describe $P --format='value(projectNumber)')
gcloud iam service-accounts add-iam-policy-binding play-upload@$P.iam.gserviceaccount.com --project=$P \
  --role=roles/iam.workloadIdentityUser \
  --member="principalSet://iam.googleapis.com/projects/$N/locations/global/workloadIdentityPools/github/attribute.repository_id/1420427181"
echo "PLAY_IDENTITY_PROVIDER = projects/$N/locations/global/workloadIdentityPools/github/providers/termchat"
echo "PLAY_SERVICE_ACCOUNT = play-upload@$P.iam.gserviceaccount.com"
```

In this order: an environment that is not there yet would be made without the approval rule.

1. **Play Console**, Users and permissions, Invite new users: the address of the service account. Under App permissions choose termchat.app only, and there the right to release to production. No account permissions.
2. **GitHub**, Settings, Environments, `google-play`: Required reviewers, yourself; leave "Prevent self-review" off, or nobody could approve; "Allow administrators to bypass" off; Deployment branches and tags, a **tag** rule `v*`.
3. **GitHub**, Settings, Secrets and variables, Actions, Variables: the two lines printed above. They are not secret. Until the first one is there, the job does not run.

The first release that has the workflow is tried by hand as a draft, before the automatic run is approved: the draft must show up in the Play Console with the right version and notes, and is not sent to anyone.
