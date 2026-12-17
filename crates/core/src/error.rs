use serde::Serialize;

/// 核心错误类型。应用层（Tauri）直接把它序列化成字符串回传前端。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("路径越界或非法: {0}")]
    PathEscape(String),
    #[error("非法名称: {0}")]
    InvalidName(String),
    #[error("终端错误: {0}")]
    Terminal(String),
    #[error("{0}")]
    Other(String),
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
