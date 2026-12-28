//! The engine against a real relay. One program: a test for each file was
//! linked by itself, and CI ran them one after another.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

mod common;

mod admins;
mod backups;
mod books;
mod devices;
mod files;
mod group_channels;
mod group_join;
mod group_packs;
mod groups;
mod intros;
mod moderators;
mod pins;
mod profiles;
mod push_endpoints;
mod queues;
mod receipts;
mod relay;
mod replies;
mod restore;
mod review_2026_11_29;
mod review_2026_11c;
mod review_2026_11d;
mod review_2026_11e;
mod review_2026_12_05;
mod review_2026_12_20;
mod roster_proofs;
mod ssh_keys;
mod state_device;
mod status;
mod two_relays;
