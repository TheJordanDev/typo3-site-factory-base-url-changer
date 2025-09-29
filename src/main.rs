use std::fs::{self, File};
use std::path::{Path, PathBuf};
use anyhow::{Context, Result};
use chrono::Utc;
use clap::{Parser, Subcommand};
use colored::*;
use flate2::Compression;
use flate2::write::GzEncoder;
use flate2::read::GzDecoder;
use serde_yaml::{self, Value};
use tar::{Builder, Archive};

#[derive(Parser)]
#[command(name = "base-url-changer")]
#[command(about = "A CLI tool to update base URLs in TYPO3 site configurations")]
#[command(version = "1.0.0")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Update base URLs in site configurations
    Update {
        /// Path to the sites folder (relative or absolute)
        #[arg(short = 'f', long)]
        sites_folder: PathBuf,
        
        /// URL prefix to prepend to site IDs
        #[arg(short = 'p', long)]
        prefix: String,
        
        /// Perform a dry run without making changes
        #[arg(long)]
        dry_run: bool,
        
        /// Skip creating backup
        #[arg(long)]
        skip_backup: bool,
    },
    /// Restore from a backup file
    Restore {
        /// Path to the backup tar.gz file
        #[arg(short = 'b', long)]
        backup_file: PathBuf,
        
        /// Target directory to restore to (optional, defaults to backup location)
        #[arg(short = 't', long)]
        target_dir: Option<PathBuf>,
    },
}

fn create_backup(sites_folder: &Path) -> Result<PathBuf> {
    let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
    let parent = sites_folder.parent().unwrap_or(Path::new("."));
    let folder_name = sites_folder.file_name().unwrap().to_string_lossy();
    let backup_file = parent.join(format!("{}_backup_{}.tar.gz", folder_name, timestamp));
    
    println!("{} Creating backup: {} ...", "📦".blue(), backup_file.display().to_string().cyan());
    
    let tar_gz = File::create(&backup_file)
        .with_context(|| format!("Failed to create backup file: {}", backup_file.display()))?;
    let enc = GzEncoder::new(tar_gz, Compression::default());
    let mut tar = Builder::new(enc);
    
    tar.append_dir_all(folder_name.as_ref(), sites_folder)
        .with_context(|| "Failed to create tar archive")?;
    tar.finish()
        .with_context(|| "Failed to finalize tar archive")?;
    
    println!("{} Backup created successfully.", "✅".green());
    Ok(backup_file)
}

fn restore_from_backup(backup_file: &Path, target_dir: Option<&Path>) -> Result<()> {
    // Canonicalize the backup file path to handle relative paths
    let backup_file = fs::canonicalize(backup_file)
        .with_context(|| format!("Backup file not found: {}", backup_file.display()))?;
    
    let target = match target_dir {
        Some(dir) => dir.to_path_buf(),
        None => {
            // Default to the parent directory of the backup file, or current directory if no parent
            backup_file.parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        }
    };
    
    println!("{} Restoring from backup: {} ...", "📦".blue(), backup_file.display().to_string().cyan());
    println!("{} Target directory: {}", "📁".blue(), target.display().to_string().cyan());
    
    let tar_gz = File::open(&backup_file)
        .with_context(|| format!("Failed to open backup file: {}", backup_file.display()))?;
    let tar = GzDecoder::new(tar_gz);
    let mut archive = Archive::new(tar);
    
    archive.unpack(&target)
        .with_context(|| format!("Failed to extract backup to: {}", target.display()))?;
    
    println!("{} Restore completed successfully.", "✅".green());
    Ok(())
}

fn preview_yaml_change(config_file: &Path, new_base: &str) -> Result<(String, String)> {
    let content = fs::read_to_string(config_file)
        .with_context(|| format!("Failed to read config file: {}", config_file.display()))?;
    
    let mut data: Value = serde_yaml::from_str(&content)
        .with_context(|| format!("Failed to parse YAML in: {}", config_file.display()))?;
    
    let old_base = data.get("base")
        .and_then(|v| v.as_str())
        .unwrap_or("(not set)")
        .to_string();
    
    // Update the base field
    if let Value::Mapping(ref mut map) = data {
        map.insert(
            Value::String("base".to_string()),
            Value::String(new_base.to_string())
        );
    }
    
    Ok((old_base, new_base.to_string()))
}

fn update_yaml_base(config_file: &Path, new_base: &str) -> Result<()> {
    let content = fs::read_to_string(config_file)
        .with_context(|| format!("Failed to read config file: {}", config_file.display()))?;
    
    let mut data: Value = serde_yaml::from_str(&content)
        .with_context(|| format!("Failed to parse YAML in: {}", config_file.display()))?;
    
    // Update the base field
    if let Value::Mapping(ref mut map) = data {
        map.insert(
            Value::String("base".to_string()),
            Value::String(new_base.to_string())
        );
    }
    
    let updated_content = serde_yaml::to_string(&data)
        .with_context(|| "Failed to serialize updated YAML")?;
    
    fs::write(config_file, updated_content)
        .with_context(|| format!("Failed to write updated config: {}", config_file.display()))?;
    
    Ok(())
}

fn process_sites_folder(sites_folder: &Path, prefix: &str, dry_run: bool, skip_backup: bool) -> Result<()> {
    // Resolve folder to absolute path
    let sites_folder = fs::canonicalize(sites_folder)
        .with_context(|| format!("Folder not found: {}", sites_folder.display()))?;
    
    // Check if it's a directory
    if !sites_folder.is_dir() {
        anyhow::bail!("Path is not a directory: {}", sites_folder.display());
    }
    
    println!("{} Processing sites folder: {}", "🚀".yellow(), sites_folder.display().to_string().cyan());
    
    // Create timestamped backup (unless skipped or dry run)
    let backup_file = if !skip_backup && !dry_run {
        Some(create_backup(&sites_folder)?)
    } else if dry_run {
        println!("{} Skipping backup (dry run mode)", "ℹ️".blue());
        None
    } else {
        println!("{} Skipping backup (--skip-backup flag)", "ℹ️".blue());
        None
    };
    
    // Process each site folder
    let mut updated_count = 0;
    let mut skipped_count = 0;
    
    let entries = fs::read_dir(&sites_folder)
        .with_context(|| format!("Failed to read directory: {}", sites_folder.display()))?;
    
    for entry in entries {
        let entry = entry?;
        let site_dir = entry.path();
        
        if !site_dir.is_dir() {
            continue;
        }
        
        let site_id = site_dir.file_name().unwrap().to_string_lossy();
        let config_file = site_dir.join("config.yaml");
        
        if !config_file.exists() {
            println!("{} Skipping '{}': no config.yaml", "⚠️".yellow(), site_id.bright_yellow());
            skipped_count += 1;
            continue;
        }
        
        let new_base = format!("{}{}", prefix, site_id);
        
        if dry_run {
            match preview_yaml_change(&config_file, &new_base) {
                Ok((old_base, new_base)) => {
                    println!("{} {} → {} → {}", 
                        "🔍".cyan(),
                        config_file.display().to_string().bright_blue(),
                        format!("base: {}", old_base).red(),
                        format!("base: {}", new_base).green()
                    );
                    updated_count += 1;
                }
                Err(e) => {
                    println!("{} Error previewing {}: {}", "❌".red(), config_file.display(), e);
                }
            }
        } else {
            println!("{} Updating {} → base: {}", 
                "📝".green(), 
                config_file.display().to_string().bright_blue(), 
                new_base.green()
            );
            
            match update_yaml_base(&config_file, &new_base) {
                Ok(_) => updated_count += 1,
                Err(e) => {
                    println!("{} Error updating {}: {}", "❌".red(), config_file.display(), e);
                }
            }
        }
    }
    
    // Summary
    println!("\n{} {}!", "🎉".green(), if dry_run { "Dry run completed" } else { "All done" }.bright_green());
    
    if let Some(backup_file) = backup_file {
        println!("{} Backup saved at: {}", "📂".blue(), backup_file.display().to_string().cyan());
    }
    
    println!("{} {} {} site(s)", "📊".blue(), 
        if dry_run { "Would update" } else { "Updated" }, 
        updated_count.to_string().bright_green()
    );
    
    if skipped_count > 0 {
        println!("{} Skipped {} site(s) (no config.yaml)", "⚠️".yellow(), skipped_count.to_string().yellow());
    }
    
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    
    match cli.command {
        Commands::Update { sites_folder, prefix, dry_run, skip_backup } => {
            if dry_run {
                println!("{} Running in dry-run mode - no changes will be made", "ℹ️".blue().bold());
            }
            process_sites_folder(&sites_folder, &prefix, dry_run, skip_backup)?;
        }
        Commands::Restore { backup_file, target_dir } => {
            restore_from_backup(&backup_file, target_dir.as_deref())?;
        }
    }
    
    Ok(())
}
