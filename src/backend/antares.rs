//! Core adapter for Antares' self-implemented backend implementations.
//!
//! Format parsing lives in the `antares-backends` crate; this driver only
//! bridges the crate's listing/extraction API to the archive engine.
use super::*;

pub(super) struct Antares;

fn crate_job(job: Option<&Job>) -> Option<&dyn antares_backends::Job> {
    job.map(|job| job as &dyn antares_backends::Job)
}

impl Backend for Antares {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        antares_backends::accepts_file("", header, multipart)
    }

    fn accepts_file(&self, path: &str, header: &[u8], multipart: bool) -> bool {
        antares_backends::accepts_file(path, header, multipart)
    }

    fn list(&self, path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
        let listed = antares_backends::list(path, password, crate_job(job))?;
        Ok(Listing {
            entries: listed.entries,
            type_: listed.type_,
            source: listed.source,
            method: listed.method,
            backend: BackendKind::Antares,
            ..Default::default()
        })
    }

    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        password: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        antares_backends::extract(
            &listing.type_,
            &listing.source,
            items,
            destination,
            password,
            crate_job(job),
        )
    }
}
