use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, stream};
use refract_ir::CanonicalError;
use reqwest::multipart::{Form, Part};
use serde_json::{Map, Value};

pub(crate) struct ImageForm {
    pub content_type: String,
    parts: Vec<ImagePart>,
}

struct ImagePart {
    name: String,
    filename: Option<String>,
    mime: Option<String>,
    data: Bytes,
}

impl ImageForm {
    pub fn is_multipart(content_type: &str) -> bool {
        content_type
            .split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("multipart/form-data"))
    }

    pub async fn parse(raw: Bytes, content_type: &str) -> Result<Self, CanonicalError> {
        let boundary = multer::parse_boundary(content_type)
            .map_err(|_| CanonicalError::bad_request("multipart/form-data 缺少有效的 boundary"))?;
        let mut parser = multer::Multipart::new(
            stream::once(async move { Ok::<_, std::io::Error>(raw) }),
            boundary,
        );
        let mut parts = Vec::new();
        while let Some(field) = parser.next_field().await.map_err(invalid_multipart)? {
            let name = field
                .name()
                .ok_or_else(|| CanonicalError::bad_request("multipart 表单字段缺少名称"))?
                .to_owned();
            parts.push(ImagePart {
                name,
                filename: field.file_name().map(str::to_owned),
                mime: field.content_type().map(ToString::to_string),
                data: field.bytes().await.map_err(invalid_multipart)?,
            });
        }
        let form = Self {
            content_type: content_type.to_owned(),
            parts,
        };
        if form
            .parts
            .iter()
            .filter(|part| part.is_text("model"))
            .count()
            != 1
            || form.text("model").is_none()
        {
            return Err(CanonicalError::bad_request(
                "图像编辑表单需要一个有效的 model 字段",
            ));
        }
        Ok(form)
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        let part = self.parts.iter().find(|part| part.is_text(name))?;
        std::str::from_utf8(&part.data)
            .ok()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }

    pub fn reference_count(&self) -> u32 {
        self.parts.iter().filter(|part| part.is_reference()).count() as u32
    }

    pub async fn encode_for_upstream(
        &self,
        model: &str,
        size: Option<&str>,
    ) -> Result<(Bytes, String), CanonicalError> {
        let mut form = Form::new();
        for field in &self.parts {
            let part = if field.is_text("model") {
                Part::text(model.to_owned())
            } else if field.is_text("size") && let Some(size) = size {
                Part::text(size.to_owned())
            } else {
                let mut part = Part::stream(field.data.clone());
                if let Some(filename) = &field.filename {
                    part = part.file_name(filename.clone());
                }
                if let Some(mime) = &field.mime {
                    part = part.mime_str(mime).map_err(invalid_multipart)?;
                }
                part
            };
            form = form.part(field.name.clone(), part);
        }
        let content_type = format!("multipart/form-data; boundary={}", form.boundary());
        let mut stream = Box::pin(form.into_stream());
        let mut body = BytesMut::new();
        while let Some(chunk) = stream.next().await {
            body.extend_from_slice(&chunk.map_err(invalid_multipart)?);
        }
        Ok((body.freeze(), content_type))
    }

    pub fn to_image_json(&self, model: &str) -> Result<Bytes, CanonicalError> {
        let mut body = Map::new();
        let mut images = Vec::new();
        for part in &self.parts {
            if part.is_reference() {
                images.push(Value::String(part.image_value()?));
            } else if part.name == "mask" {
                body.insert(part.name.clone(), Value::String(part.image_value()?));
            } else if part.filename.is_none() && part.name != "model" {
                let text = part.as_text()?;
                let value = if matches!(part.name.as_str(), "n" | "output_compression") {
                    let number = text.trim().parse::<u32>().map_err(|_| {
                        CanonicalError::bad_request(format!("图像参数 {} 必须是整数", part.name))
                    })?;
                    Value::from(number)
                } else {
                    Value::String(text.to_owned())
                };
                body.insert(part.name.clone(), value);
            }
        }
        body.insert("model".to_owned(), Value::String(model.to_owned()));
        if !images.is_empty() {
            body.insert("image".to_owned(), Value::Array(images));
        }
        serde_json::to_vec(&body)
            .map(Bytes::from)
            .map_err(|err| CanonicalError::codec(err.to_string()))
    }
}

impl ImagePart {
    fn is_text(&self, name: &str) -> bool {
        self.filename.is_none() && self.name == name
    }

    fn is_reference(&self) -> bool {
        !self.data.is_empty()
            && matches!(
                self.name.trim_end_matches("[]"),
                "image"
                    | "images"
                    | "input_image"
                    | "input_images"
                    | "reference_image"
                    | "reference_images"
            )
    }

    fn as_text(&self) -> Result<&str, CanonicalError> {
        std::str::from_utf8(&self.data)
            .map_err(|_| CanonicalError::bad_request("图像表单参数必须使用 UTF-8"))
    }

    fn image_value(&self) -> Result<String, CanonicalError> {
        if self.filename.is_none() {
            return Ok(self.as_text()?.to_owned());
        }
        let mime = self
            .mime
            .as_deref()
            .filter(|mime| mime.starts_with("image/"))
            .ok_or_else(|| CanonicalError::bad_request("参考图和蒙版需要提供 image/* 文件类型"))?;
        Ok(format!(
            "data:{mime};base64,{}",
            STANDARD.encode(&self.data)
        ))
    }
}

fn invalid_multipart(error: impl std::fmt::Display) -> CanonicalError {
    CanonicalError::bad_request(format!("无法读取图像 multipart 表单：{error}"))
}
