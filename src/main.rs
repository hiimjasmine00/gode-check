use colored::Colorize;
use futures_util::StreamExt;
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::Value;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Cursor;
use std::io::Write;
use std::path::PathBuf;
use std::process;

#[tokio::main]
async fn main() {
    let args = env::args().collect::<Vec<String>>();
    if args.len() < 2 {
        println!("gode-check v{}\nUsage: gode-check <release link> [option]", env!("CARGO_PKG_VERSION"));
        println!("Options:");
        println!("  --branch, -b <branch name>    Specify a branch to get the artifacts from instead of the release commit.");
        println!("  --commit, -c <commit hash>    Specify a commit to get the artifacts from instead of the release commit.");
        process::exit(0);
    }
    let url = &args[1];
    let parts = url.split('/').collect::<Vec<&str>>();
    if parts.len() < 8 {
        eprintln!("Invalid URL: {url}");
        process::exit(1);
    }

    let env_vars = env::vars().collect::<HashMap<String, String>>();
    let github_auth = env_vars.get("GODE_CHECK_GITHUB_TOKEN").map(|token| format!("Bearer {token}")).unwrap_or_default();

    let repo = format!("{}/{}", parts[3], parts[4]);
    let api_url = format!("https://api.github.com/repos/{repo}");
    let tag = parts[7];

    let client = reqwest::Client::new();

    let release = client
        .get(&format!("{api_url}/releases/tags/{tag}"))
        .header("Accept", "application/json")
        .header("User-Agent", "gode-check")
        .header("Authorization", github_auth.clone())
        .send()
        .await
        .unwrap_or_else(|e| {
            eprintln!("{}", format!("Error fetching release: {:?}", e).red());
            process::exit(1);
        })
        .json::<Value>()
        .await
        .unwrap_or_else(|e| {
            eprintln!("{}", format!("Error parsing release JSON: {:?}", e).red());
            process::exit(1);
        });

    let mut get_commit_from_release = true;

    let mut release_commit = String::new();
    if args.len() > 3 {
        let option = &args[2];
        if option == "--commit" || option == "-c" {
            release_commit = args[3].clone();
            println!("Using provided commit: {}", release_commit.cyan());
            get_commit_from_release = false;
        } else if option == "--branch" || option == "-b" {
            let branch = &args[3];
            let branch_object = client
                .get(&format!("{api_url}/branches/{branch}"))
                .header("Accept", "application/json")
                .header("User-Agent", "gode-check")
                .header("Authorization", github_auth.clone())
                .send()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error fetching branch: {:?}", e).red());
                    process::exit(1);
                })
                .json::<Value>()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error parsing branch JSON: {:?}", e).red());
                    process::exit(1);
                });
            release_commit = branch_object["commit"]["sha"].as_str().unwrap_or_default().to_string();
            println!("Commit found for branch: {}", release_commit.cyan());
            get_commit_from_release = false;
        } else {
            println!("{}", format!("Unknown option '{}', falling back to release commit...", option).yellow());
        }
    } else if args.len() == 3 {
        println!("{}", format!("Unknown option '{}', falling back to release commit...", args[2]).yellow());
    }
    
    if get_commit_from_release {
        let release_object = client
            .get(&format!("{api_url}/git/refs/tags/{tag}"))
            .header("Accept", "application/json")
            .header("User-Agent", "gode-check")
            .header("Authorization", github_auth.clone())
            .send()
            .await
            .unwrap_or_else(|e| {
                eprintln!("{}", format!("Error fetching tags: {:?}", e).red());
                process::exit(1);
            })
            .json::<Value>()
            .await
            .unwrap_or_else(|e| {
                eprintln!("{}", format!("Error parsing tags JSON: {:?}", e).red());
                process::exit(1);
            });
        if release_object["object"]["type"].as_str().unwrap_or_default() != "commit" {
            let tag_sha = release_object["object"]["sha"].as_str().unwrap_or_default();
            let tag_object = client
                .get(&format!("{api_url}/git/tags/{tag_sha}"))
                .header("Accept", "application/json")
                .header("User-Agent", "gode-check")
                .header("Authorization", github_auth.clone())
                .send()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error fetching tag object: {:?}", e).red());
                    process::exit(1);
                })
                .json::<Value>()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error parsing tag object JSON: {:?}", e).red());
                    process::exit(1);
                });
            release_commit = tag_object["object"]["sha"].as_str().unwrap_or_default().to_string();
        } else {
            release_commit = release_object["object"]["sha"].as_str().unwrap_or_default().to_string();
        }

        println!("Commit found for release: {}", release_commit.cyan());
    }

    let artifacts = client
        .get(&format!("{api_url}/actions/artifacts?per_page=100"))
        .header("Accept", "application/json")
        .header("User-Agent", "gode-check")
        .header("Authorization", github_auth.clone())
        .send()
        .await
        .unwrap_or_else(|e| {
            eprintln!("{}", format!("Error fetching artifacts: {:?}", e).red());
            process::exit(1);
        })
        .json::<Value>()
        .await
        .unwrap_or_else(|e| {
            eprintln!("{}", format!("Error parsing artifacts JSON: {:?}", e).red());
            process::exit(1);
        })["artifacts"]
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .filter(|a| {
            a["workflow_run"]["head_sha"].as_str().unwrap_or_default().starts_with(&release_commit)
        })
        .cloned()
        .collect::<Vec<Value>>();

    let artifacts_len = artifacts.len();
    if artifacts_len < 1 {
        eprintln!("{}", "No artifacts found for the commit".red());
        process::exit(1);
    } else if artifacts_len > 1 {
        println!("{}", format!("{} artifacts found!", artifacts_len).green());
    } else {
        println!("{}", "Artifact found!".green());
    }

    let temp_dir = std::env::temp_dir().join("gode-check");
    if temp_dir.exists() {
        fs::remove_dir_all(&temp_dir).unwrap_or_else(|e| {
            eprintln!("{}", format!("Failed to clean temporary directory: {:?}", e).red());
            process::exit(1);
        });
    }

    fs::create_dir(&temp_dir).unwrap_or_else(|e| {
        eprintln!("{}", format!("Failed to create temporary directory: {:?}", e).red());
        process::exit(1);
    });

    let artifact_dir = temp_dir.join("artifact");
    fs::create_dir(&artifact_dir).unwrap_or_else(|e| {
        eprintln!("{}", format!("Failed to create artifact directory: {:?}", e).red());
        process::exit(1);
    });

    let release_dir = temp_dir.join("release");
    fs::create_dir(&release_dir).unwrap_or_else(|e| {
        eprintln!("{}", format!("Failed to create release directory: {:?}", e).red());
        process::exit(1);
    });

    let mut geode_files: HashMap<u64, Vec<PathBuf>> = HashMap::new();

    for artifact in &artifacts {
        let id = artifact["id"].as_u64().unwrap_or_default();
        let name = artifact["name"].as_str().unwrap_or_default();
        let workflow_run_id = artifact["workflow_run"]["id"].as_u64().unwrap_or_default();

        println!("Downloading artifact {} from run {}...", id, workflow_run_id);

        let artifact_path = artifact_dir.join(id.to_string());
        if !artifact_path.exists() {
            fs::create_dir(&artifact_path).unwrap_or_else(|e| {
                eprintln!("{}", format!("Failed to create artifact directory: {:?}", e).red());
                process::exit(1);
            });
        }

        if github_auth.is_empty() && name.ends_with(".geode") {
            eprintln!("{}", "Downloading .geode files from artifacts requires a GitHub token. Please set the GODE_CHECK_GITHUB_TOKEN environment variable.".red());
            process::exit(1);
        }

        let response: reqwest::Response;
        if github_auth.is_empty() {
            let suite_id = client
                .get(&format!("{api_url}/actions/runs/{workflow_run_id}"))
                .header("Accept", "application/json")
                .header("User-Agent", "gode-check")
                .header("Authorization", github_auth.clone())
                .send()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error fetching workflow run: {:?}", e).red());
                    process::exit(1);
                })
                .json::<Value>()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error parsing workflow run JSON: {:?}", e).red());
                    process::exit(1);
                })["check_suite_id"].as_u64().unwrap_or_default();

            response = client
                .get(&format!("https://nightly.link/{repo}/suites/{suite_id}/artifacts/{id}"))
                .header("Accept", "application/octet-stream")
                .send()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error downloading artifact: {:?}", e).red());
                    process::exit(1);
                });
        } else {
            response = client
                .get(&format!("{api_url}/actions/artifacts/{id}/zip"))
                .header("User-Agent", "gode-check")
                .header("Authorization", github_auth.clone())
                .send()
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{}", format!("Error downloading artifact: {:?}", e).red());
                    process::exit(1);
                });
        }

        let total_size = response.content_length().unwrap_or_else(|| {
            eprintln!("{}", "Failed to get content length for artifact".red());
            process::exit(1);
        });

        let pb = ProgressBar::new(total_size);
        pb.set_style(ProgressStyle::default_bar()
            .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {bytes}/{total_bytes} ({eta})")
            .unwrap_or_else(|e| {
                eprintln!("{}", format!("Error setting progress bar style: {:?}", e).red());
                process::exit(1);
            })
            .progress_chars("#>-"));

        let mut zip_data: Cursor<Vec<u8>> = Cursor::new(vec![]);

        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.unwrap_or_else(|e| {
                eprintln!("{}", format!("Error reading artifact chunk: {:?}", e).red());
                process::exit(1);
            });
            zip_data.get_mut().extend_from_slice(&chunk);
            pb.inc(chunk.len() as u64);
        }
        pb.finish_with_message("Download complete");

        if name.ends_with(".geode") {
            let artifact_file_path = artifact_path.join(name);
            fs::write(&artifact_file_path, zip_data.get_ref()).unwrap_or_else(|e| {
                eprintln!("{}", format!("Error writing artifact file: {:?}", e).red());
                process::exit(1);
            });
        }
        else {
            if !zip_data.get_ref().starts_with(b"PK") {
                println!("{}", "Downloaded artifact is not a valid zip file:".yellow());
                println!("{}", String::from_utf8_lossy(zip_data.get_ref()).yellow());
                continue;
            }

            let mut zip = zip::ZipArchive::new(zip_data).unwrap_or_else(|e| {
                eprintln!("{}", format!("Error reading zip archive: {:?}", e).red());
                process::exit(1);
            });
            zip.extract(&artifact_path).unwrap_or_else(|e| {
                eprintln!("{}", format!("Error extracting zip archive: {:?}", e).red());
                process::exit(1);
            });
        }

        geode_files.insert(id, fs::read_dir(&artifact_path).unwrap_or_else(|e| {
            eprintln!("{}", format!("Error reading artifact directory: {:?}", e).red());
            process::exit(1);
        }).filter_map(Result::ok).filter(|f| f.path().extension().map(|e| e == "geode").unwrap_or(false)).map(|f| f.path()).collect());
    }

    if geode_files.is_empty() {
        eprintln!("{}", "No .geode files found in artifacts".red());
        process::exit(1);
    }

    println!("Downloading release file...");

    let release_asset = release["assets"].as_array().unwrap_or_else(|| {
        eprintln!("{}", "No assets found in the release".red());
        process::exit(1);
    }).iter().find(|asset| {
        asset["name"].as_str().unwrap_or_default().ends_with(".geode")
    }).unwrap_or_else(|| {
        eprintln!("{}", "No .geode file found in the release".red());
        process::exit(1);
    });

    let release_path = release_dir.join(release_asset["name"].as_str().unwrap_or_default());
    let response = client
        .get(release_asset["browser_download_url"].as_str().unwrap_or_default())
        .header("Accept", "application/octet-stream")
        .send()
        .await
        .unwrap_or_else(|e| {
            eprintln!("{}", format!("Error downloading release file: {:?}", e).red());
            process::exit(1);
        });

    let total_size = response.content_length().unwrap_or_else(|| {
        eprintln!("{}", "Failed to get content length for release file".red());
        process::exit(1);
    });

    let pb = ProgressBar::new(total_size);
    pb.set_style(ProgressStyle::default_bar()
        .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {bytes}/{total_bytes} ({eta})")
        .unwrap_or_else(|e| {
            eprintln!("{}", format!("Error setting progress bar style: {:?}", e).red());
            process::exit(1);
        })
        .progress_chars("#>-"));

    let mut file = fs::File::create(&release_path).unwrap_or_else(|e| {
        eprintln!("{}", format!("Error creating release file: {:?}", e).red());
        process::exit(1);
    });

    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap_or_else(|e| {
            eprintln!("{}", format!("Error reading release chunk: {:?}", e).red());
            process::exit(1);
        });
        file.write_all(&chunk).unwrap_or_else(|e| {
            eprintln!("{}", format!("Error writing to release file: {:?}", e).red());
            process::exit(1);
        });
        pb.inc(chunk.len() as u64);
    }
    pb.finish_with_message("Download complete");

    for artifact in &artifacts {
        let id = artifact["id"].as_u64().unwrap_or_default();
        if geode_files.len() > 1 {
            println!("{}", format!("Artifact {} ({}):", id, &artifact["name"].as_str().unwrap_or_default()).yellow());
        }

        let artifact_files_opt = &geode_files.get(&id);
        if !artifact_files_opt.is_some() {
            continue;
        }

        let artifact_files = artifact_files_opt.unwrap();
        for artifact_file in artifact_files {
            let artifact_data = fs::read(artifact_file).unwrap_or_else(|e| {
                eprintln!("{}", format!("Error opening artifact file: {:?}", e).red());
                process::exit(1);
            });
            let release_data = fs::read(&release_path).unwrap_or_else(|e| {
                eprintln!("{}", format!("Error opening release file: {:?}", e).red());
                process::exit(1);
            });

            let artifact_hash = sha256::digest(artifact_data);
            let release_hash = sha256::digest(release_data);

            let comparison = if artifact_files.len() > 1 {
                format!("Comparison ({}):", artifact_file.file_name().unwrap_or_default().to_string_lossy()).blue()
            } else {
                "Comparison:".blue()
            };

            if artifact_hash == release_hash {
                println!("{} {}", comparison, "✅ Match".green());
            } else {
                println!("{} {}", comparison, "❌ Mismatch".red());
            }

            println!("Artifact hash: {}", artifact_hash.cyan());
            println!("Release hash: {}", release_hash.cyan());
        }
    }
}
