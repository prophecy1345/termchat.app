---
title: "My next release will ask my phone first"
description: "Uploads to Google Play from CI, without a stored key, and with a yes or no question in termchat.app before anything goes out. How it works, and what a yes on the phone does not protect."
date: 2026-12-28T22:00:54Z
lang: en
draft: true
---

Every release of termchat.app ended with the same chore. The build was done, signed and published, and then I downloaded a file from GitHub, opened the Play Console, uploaded the same file there, pasted the release notes and pressed a few buttons. I release often. So I did this often.

Today I finally asked the obvious question: doesn't Google have an API for this?

It does.

## The key I did not want

The usual way is to make a key for a Google service account and put it into the secrets of the repository. It works until somebody else has the key, and then it works for them too.

There is a way without one. When the job starts, GitHub tells Google which repository, which environment and which tag it runs for, and Google gives it a token for 20 minutes. There is no key to store, so there is none to lose. That token can release one app and do nothing else.

The job also builds nothing. It takes the file from the release that is already public, checks its hash and where it was built, and passes it on. The one you can download is the one Google gets.

## One button too many

I did not want releases to go out entirely by themselves, though. A release on Google Play cannot be taken back. So the job waits until I approve it, and GitHub has a button for that.

And the button is on GitHub. So: get the notification, open the browser, sign in, find the run, press it. I had replaced one chore with a smaller one.

Then it hit me that I write a messenger. A messenger that can already [ask a person yes or no](/docs/scripts/#ask-for-approval-before-a-script-step) from a script:

```sh
if termchat ask alice "Deploy build 42 to staging?" --timeout 10m; then
    ./deploy-staging build-42
fi
```

I had built the thing and was not using it for my own releases. A small script now sits between the two. It checks the file, sends me the version and the release notes, and waits. Two buttons under the message: **Yes** and **No**. Yes approves the job, No rejects it, and if I am asleep, nothing happens and the job keeps waiting.

The question goes end-to-end encrypted, from my Mac to my phone, and only an answer from the phone counts.

## What a yes does not protect

It is easy to look at two buttons on a phone and think "second factor". It isn't one. My Mac is signed in to GitHub, and that sign-in can approve the job without asking the phone at all. The question saves me a trip to the browser. The lock is elsewhere: in the signature of the app, and in the rules on GitHub and at Google.

And whoever holds my unlocked phone can press Yes. They can only answer what the Mac has asked, about a file that is already published and signed. But they can.

## Where it stands

I tried it with a trial question: the real file, the real check, the real message on my phone, and a pretend GitHub at the other end. I pressed Yes, and it arrived. The first real upload comes with the next release, and it goes in as a draft that nobody gets until I have looked at it.

If you want the same for your own releases or deploys, the [script](https://github.com/prophecy1345/termchat.app/blob/main/scripts/play-approve.sh) is short, and the [guide](/docs/scripts/) explains how to set up `ask`. The design, with what we decided against, is in [ADR-105](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/105-google-play-upload.md).

What would you like your server to ask you before it does it?
