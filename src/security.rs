use crate::pdf::Document;
use anyhow::{ensure, Context, Result};
use std::{io::Write, path::Path};

pub fn unprotected_copy(source: &[u8], current: &Document, password: &str) -> Result<Vec<u8>> {
    ensure!(current.encrypted(), "이미 보안이 설정되어 있지 않습니다.");
    ensure!(
        current.unsigned(),
        "전자서명된 PDF의 보안 설정은 변경할 수 없습니다."
    );
    let parsed =
        lopdf::Document::load_mem(source).context("PDF의 암호 보안 정보를 읽을 수 없습니다.")?;
    parsed
        .authenticate_owner_password(password)
        .context("소유자 암호가 맞지 않거나 지원하지 않는 암호 보안 방식입니다.")?;

    // Open a separate handle: the original session retains its password and permissions.
    let authorized = Document::open(source.to_vec(), password)?;
    let copy = authorized.write_without_security()?;
    let opened =
        Document::open(copy.clone(), "").context("암호 없는 PDF 사본을 확인할 수 없습니다.")?;
    ensure!(
        !opened.encrypted() && opened.count() == current.count(),
        "PDF 사본의 보안 해제 또는 페이지 보존을 확인할 수 없습니다."
    );
    Ok(copy)
}

pub fn save_new_copy(path: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf")),
        "저장할 파일의 확장자를 .pdf로 지정하세요."
    );
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file =
        tempfile::NamedTempFile::new_in(parent).context("PDF를 저장할 폴더에 쓸 수 없습니다.")?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|err| {
        if err.error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::anyhow!("같은 이름의 파일이 있습니다. 원본과 기존 파일을 보호하기 위해 다른 이름을 선택하세요.")
        } else {
            anyhow::Error::new(err.error).context("PDF 사본을 저장할 수 없습니다.")
        }
    })?;
    Ok(())
}

pub(crate) fn verify(dir: &Path, original: &crate::session::Session) -> Result<()> {
    use lopdf::{
        dictionary,
        encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter},
        EncryptionState, EncryptionVersion, Object, Permissions,
    };
    use std::{collections::BTreeMap, sync::Arc};
    let owner = "fixture-owner-strong";
    let text = |doc: &Document| -> Result<String> {
        Ok(doc
            .page(0)?
            .layout()?
            .glyphs
            .iter()
            .map(|glyph| glyph.ch)
            .collect())
    };
    ensure!(unprotected_copy(original.bytes(), &original.doc, owner).is_err());
    for (i, (algorithm, user)) in [
        (2, "fixture-reader"),
        (4, ""),
        (4, owner),
        (5, "fixture-reader"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut source = lopdf::Document::load_mem(original.bytes())?;
        source.trailer.set(
            "ID",
            vec![
                Object::string_literal("test-security-pdf"),
                Object::string_literal("test-security-pdf"),
            ],
        );
        let info = source
            .add_object(dictionary! { "Title" => Object::string_literal("Security fixture") });
        source.trailer.set("Info", info);
        let permissions = Permissions::PRINTABLE;
        let key = [49_u8; 32]; // Test-only file key.
        let filter: Arc<dyn CryptFilter> = if algorithm == 4 {
            Arc::new(Aes128CryptFilter)
        } else {
            Arc::new(Aes256CryptFilter)
        };
        let filters = BTreeMap::from([(b"StdCF".to_vec(), filter)]);
        let version = match algorithm {
            2 => EncryptionVersion::V2 {
                document: &source,
                owner_password: owner,
                user_password: user,
                permissions,
                key_length: 128,
            },
            4 => EncryptionVersion::V4 {
                document: &source,
                encrypt_metadata: true,
                crypt_filters: filters,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: owner,
                user_password: user,
                permissions,
            },
            _ => EncryptionVersion::V5 {
                encrypt_metadata: true,
                crypt_filters: filters,
                file_encryption_key: &key,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: owner,
                user_password: user,
                permissions,
            },
        };
        let state = EncryptionState::try_from(version)?;
        source.encrypt(&state)?;
        let mut bytes = Vec::new();
        source.save_to(&mut bytes)?;
        let path = dir.join(format!("locked-{i}.pdf"));
        std::fs::write(&path, &bytes)?;
        let session =
            crate::session::Session::open(bytes.clone(), Some(path.clone()), user.into())?;
        ensure!(session.doc.encrypted() && !session.dirty());
        ensure!(unprotected_copy(session.bytes(), &session.doc, "wrong").is_err());
        if user != owner {
            ensure!(unprotected_copy(session.bytes(), &session.doc, user).is_err());
        }
        let copy = unprotected_copy(session.bytes(), &session.doc, owner)
            .with_context(|| format!("security fixture {i}, algorithm {algorithm}"))?;
        ensure!(save_new_copy(&path, &copy).is_err());
        let destination = dir.join(format!("unprotected-{i}.pdf"));
        save_new_copy(&destination, &copy)?;
        ensure!(save_new_copy(&destination, b"must not overwrite").is_err());
        let reopened = Document::open(std::fs::read(destination)?, "")?;
        ensure!(!reopened.encrypted() && reopened.editable() && reopened.extractable());
        ensure!(reopened.count() == session.doc.count() && text(&reopened)? == text(&session.doc)?);
        ensure!(reopened.page(0)?.render(1.)? == session.doc.page(0)?.render(1.)?);
        let decoded = lopdf::Document::load_mem(&copy)?;
        ensure!(
            !decoded.is_encrypted()
                && decoded
                    .get_dictionary(decoded.trailer.get(b"Info")?.as_reference()?)?
                    .get(b"Title")?
                    .as_str()?
                    == b"Security fixture"
        );
        ensure!(std::fs::read(path)? == bytes && session.doc.encrypted() && !session.dirty());
    }
    Ok(())
}
