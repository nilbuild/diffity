use std::path::Path;

use crate::core::search::{self, SearchOptions, SearchResult};
use crate::core::tree;
use crate::core::types::{FileContent, TreeEntry};
use crate::core::AppError;

use super::repo::blocking;

#[tauri::command]
pub async fn list_tree(repo_path: String, pr: Option<u64>) -> Result<Vec<TreeEntry>, AppError> {
    blocking(move || match pr {
        Some(number) => tree::list_pr_tree(Path::new(&repo_path), number),
        None => tree::list_tree(Path::new(&repo_path)),
    })
    .await
}

#[tauri::command]
pub async fn read_file(repo_path: String, path: String, pr: Option<u64>) -> Result<FileContent, AppError> {
    blocking(move || match pr {
        Some(number) => tree::read_pr_file(Path::new(&repo_path), number, &path),
        None => tree::read_file(Path::new(&repo_path), &path),
    })
    .await
}

#[tauri::command]
pub async fn read_file_base64(repo_path: String, path: String, pr: Option<u64>) -> Result<String, AppError> {
    blocking(move || match pr {
        Some(number) => tree::read_pr_file_base64(Path::new(&repo_path), number, &path),
        None => tree::read_file_base64(Path::new(&repo_path), &path),
    })
    .await
}

#[tauri::command]
pub async fn search_code(repo_path: String, options: SearchOptions) -> Result<SearchResult, AppError> {
    blocking(move || search::search_code(Path::new(&repo_path), &options)).await
}
