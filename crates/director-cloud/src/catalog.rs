//! Where a project can run and sync, for the Cloud Setup Wizard (spec §68):
//! the provider's own pages, what its page said when someone last read it,
//! and what to check before signing up.
//!
//! Offers change and depend on the person and country, so nothing here is
//! stated as current: every entry carries the date it was read, and people
//! are sent to the official page. Entries whose page could not be read are
//! left out rather than written from memory.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Use {
    /// Runs the headless runtime.
    Compute,
    /// Holds the sealed project.
    Storage,
}

/// How Director works with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// Director creates and deletes machines there (`director machine`).
    Provisioned,
    /// You create the machine; Director takes over through SSH
    /// (`director host`).
    OverSsh,
    /// S3-compatible storage (`director cloud connect s3`).
    S3,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub uses: &'static [Use],
    pub support: Support,
    /// The provider's official page for the offer or price.
    pub url: &'static str,
    /// What that page said on [`Entry::read_on`].
    pub page_said: &'static str,
    /// What to check there before relying on it.
    pub check: &'static str,
    pub read_on: &'static str,
}

const READ: &str = "2026-12-16";

pub const CATALOG: &[Entry] = &[
    Entry {
        id: "hetzner",
        name: "Hetzner Cloud",
        uses: &[Use::Compute],
        support: Support::Provisioned,
        url: "https://docs.hetzner.com/cloud/billing/faq/",
        page_said: "Billed by the started hour up to a monthly cap, for as long as the server \
                    exists, also while it is powered off. IPv4 addresses, snapshots and backups \
                    are extra.",
        check: "Account verification, and which locations have the size you want.",
        read_on: READ,
    },
    Entry {
        id: "digitalocean",
        name: "DigitalOcean",
        uses: &[Use::Compute],
        support: Support::Provisioned,
        url: "https://docs.digitalocean.com/products/droplets/details/pricing/",
        page_said: "Billed by the second with a small minimum, also while powered off; most \
                    plans are capped each month. Charges end when the Droplet is destroyed.",
        check: "Whether your size has a monthly cap, and the price of extra outbound transfer.",
        read_on: READ,
    },
    Entry {
        id: "oracle",
        name: "Oracle Cloud Free Tier",
        uses: &[Use::Compute],
        support: Support::OverSsh,
        url: "https://docs.oracle.com/en-us/iaas/Content/FreeTier/freetier_topic-Always_Free_Resources.htm",
        page_said: "Always Free: Arm capacity equal to 2 OCPUs and 12 GB memory, or two small AMD \
                    machines, with 200 GB of disk, in your home region. Idle Always Free machines \
                    may be reclaimed.",
        check: "The idle rule: a runtime that waits for work may count as idle. Capacity in your \
                home region. Arm needs a Director built for aarch64.",
        read_on: READ,
    },
    Entry {
        id: "google",
        name: "Google Cloud",
        uses: &[Use::Compute],
        support: Support::OverSsh,
        url: "https://docs.cloud.google.com/free/docs/free-cloud-features",
        page_said: "One e2-micro machine a month in three US regions without an end date; new \
                    customers get a $300 credit for 90 days. A payment method is required.",
        check: "The machine is small for builds. What happens when the trial ends: its resources \
                are stopped, then deleted.",
        read_on: READ,
    },
    Entry {
        id: "aws",
        name: "Amazon Web Services",
        uses: &[Use::Compute, Use::Storage],
        support: Support::OverSsh,
        url: "https://aws.amazon.com/free/",
        page_said: "New customers get up to $200 in credits; a free-plan account closes after 6 \
                    months or when the credits are used.",
        check: "Which services the free plan covers, and export the project before it closes.",
        read_on: READ,
    },
    Entry {
        id: "azure-students",
        name: "Azure for Students",
        uses: &[Use::Compute],
        support: Support::OverSsh,
        url: "https://azure.microsoft.com/en-us/free/students",
        page_said: "$100 credit for 12 months for full-time university students, without a credit \
                    card, plus some hours of small machines.",
        check: "Your eligibility, and that services stop when the credit is used.",
        read_on: READ,
    },
    Entry {
        id: "codespaces",
        name: "GitHub Codespaces",
        uses: &[Use::Compute],
        support: Support::OverSsh,
        url: "https://docs.github.com/en/billing/concepts/product-billing/github-codespaces",
        page_said: "Personal accounts include 120 compute hours and 15 GB of storage a month (more \
                    with Pro). Use stops at the quota unless a payment method is on file.",
        check: "A codespace stops when idle, so it suits short sessions and not a runtime that \
                waits for work.",
        read_on: READ,
    },
    Entry {
        id: "r2",
        name: "Cloudflare R2",
        uses: &[Use::Storage],
        support: Support::S3,
        url: "https://developers.cloudflare.com/r2/pricing/",
        page_said: "10 GB a month of standard storage, 1 million writes and 10 million reads are \
                    included; downloads are not charged.",
        check: "Make a token for one bucket only. A price change is announced for 2027.",
        read_on: READ,
    },
    Entry {
        id: "b2",
        name: "Backblaze B2",
        uses: &[Use::Storage],
        support: Support::S3,
        url: "https://www.backblaze.com/cloud-storage/pricing",
        page_said: "",
        check: "The price and free amount. Director needs conditional writes, which it tests \
                when you connect.",
        read_on: READ,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_dated_official_and_say_what_to_check() {
        let mut ids = std::collections::BTreeSet::new();
        for e in CATALOG {
            assert!(ids.insert(e.id), "{} twice", e.id);
            assert!(e.url.starts_with("https://"), "{}", e.id);
            assert!(!e.check.is_empty() && !e.uses.is_empty(), "{}", e.id);
            assert!(e.read_on.parse::<chrono::NaiveDate>().is_ok(), "{}", e.id);
        }
    }
}
