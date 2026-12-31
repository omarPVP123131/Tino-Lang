//! Chequeo y contratos del compilador Tino (RFC 0002 + RFC 0006):
//! el chequeador (`check`) conduce al demostrador (`contract`)
//! paso a paso — estado `Cs` en el entorno, sitios de certificado,
//! refinamiento por ramas — asi que viven en un solo crate con
//! dos modulos. Depende solo de la fundacion (`tino-syntax`);
//! el verificador independiente jamas lo toca.

pub mod check;
pub mod contract;
