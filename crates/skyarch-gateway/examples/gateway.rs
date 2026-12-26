//! The gateway as `skyarchd --gateway` has it, that trusts one more certificate: for trying it against a
//! stand-in for a service (`spikes/shared-models`). `gateway certificate.der`

use rustls::pki_types::CertificateDer;
use skyarch_gateway::{Roots, serve};

fn main() -> std::io::Result<()> {
    let certificate = std::env::args_os().nth(1).map(std::fs::read).transpose()?;
    let roots = Roots::with(certificate.map(CertificateDer::from));
    serve(roots.map_err(std::io::Error::other)?)
}
