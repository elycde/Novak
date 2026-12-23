use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Instant;
use windows::core::HSTRING;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::{FileAccessMode, StorageFile};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};

pub struct ConversionProgress {
    pub completed: usize,
    pub total: usize,
    pub errors: usize,
    pub elapsed_secs: f32,
    pub done: bool,
    pub cancelled: bool,
    pub dest_folder: PathBuf,
    pub last_error: Option<String>,
}

pub fn scan_arw_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("arw") {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    files
}

pub fn default_output_folder(source: &Path) -> PathBuf {
    source.join("JPG_Windows")
}

pub fn start_conversion(
    files: Vec<PathBuf>,
    dest_folder: PathBuf,
    cancel_flag: Arc<AtomicBool>,
) -> mpsc::Receiver<ConversionProgress> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let start = Instant::now();
        let total = files.len();

        if let Err(e) = fs::create_dir_all(&dest_folder) {
            let _ = tx.send(ConversionProgress {
                completed: 0,
                total,
                errors: total,
                elapsed_secs: start.elapsed().as_secs_f32(),
                done: true,
                cancelled: false,
                dest_folder,
                last_error: Some(format!("Не удалось создать папку: {e}")),
            });
            return;
        }

        let max_threads = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(total.max(1));

        let next_idx = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicUsize::new(0));
        let errors = Arc::new(AtomicUsize::new(0));
        let files = Arc::new(files);
        let dest = Arc::new(dest_folder.clone());

        let mut handles = Vec::with_capacity(max_threads);
        for _ in 0..max_threads {
            let next_idx = Arc::clone(&next_idx);
            let completed = Arc::clone(&completed);
            let errors = Arc::clone(&errors);
            let files = Arc::clone(&files);
            let dest = Arc::clone(&dest);
            let cancel = Arc::clone(&cancel_flag);
            let tx = tx.clone();

            handles.push(thread::spawn(move || {
                // Each worker thread initializes its own WinRT STA apartment (matching conveter.ps1)
                let _ = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) };

                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= files.len() {
                        break;
                    }

                    let src = &files[idx];
                    let stem = src
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("photo");
                    let out = dest.join(format!("{stem}.jpg"));

                    let mut last_err = None;
                    if let Err(e) = convert_single_raw(src, &out) {
                        errors.fetch_add(1, Ordering::Relaxed);
                        let name = src
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("file");
                        last_err = Some(format!("{name}: {e}"));
                    }

                    let done_now = completed.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = tx.send(ConversionProgress {
                        completed: done_now,
                        total: files.len(),
                        errors: errors.load(Ordering::Relaxed),
                        elapsed_secs: start.elapsed().as_secs_f32(),
                        done: false,
                        cancelled: false,
                        dest_folder: (*dest).clone(),
                        last_error: last_err,
                    });
                }

                unsafe {
                    RoUninitialize();
                }
            }));
        }

        for h in handles {
            let _ = h.join();
        }

        let _ = tx.send(ConversionProgress {
            completed: completed.load(Ordering::Relaxed),
            total,
            errors: errors.load(Ordering::Relaxed),
            elapsed_secs: start.elapsed().as_secs_f32(),
            done: true,
            cancelled: cancel_flag.load(Ordering::Relaxed),
            dest_folder,
            last_error: None,
        });
    });

    rx
}

/// Safe, verified WinRT RAW -> JPG pipeline (Bgra8 + sRGB + EXIF orientation + full stream flush).
fn convert_single_raw(src_path: &Path, out_path: &Path) -> Result<(), String> {
    let src_h = HSTRING::from(src_path.to_string_lossy().as_ref());
    let out_h = HSTRING::from(out_path.to_string_lossy().as_ref());

    let file = StorageFile::GetFileFromPathAsync(&src_h)
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let stream = file
        .OpenAsync(FileAccessMode::Read)
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let decoder = BitmapDecoder::CreateAsync(&stream)
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let pixel_w = decoder.PixelWidth().map_err(|e| e.message().to_string())?;
    let pixel_h = decoder.PixelHeight().map_err(|e| e.message().to_string())?;
    let oriented_w = decoder
        .OrientedPixelWidth()
        .map_err(|e| e.message().to_string())?;
    let oriented_h = decoder
        .OrientedPixelHeight()
        .map_err(|e| e.message().to_string())?;
    let dpi_x = decoder.DpiX().unwrap_or(96.0);
    let dpi_y = decoder.DpiY().unwrap_or(96.0);

    // Use Bgra8 (native Windows WIC / JPEG encoder format) to avoid swapped channels or broken JPGs
    let transform = BitmapTransform::new().map_err(|e| e.message().to_string())?;
    let pixel_data = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Ignore,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let bytes = pixel_data
        .DetachPixelData()
        .map_err(|e| e.message().to_string())?;

    let oriented_expected = (oriented_w as usize)
        .checked_mul(oriented_h as usize)
        .and_then(|n| n.checked_mul(4));
    let raw_expected = (pixel_w as usize)
        .checked_mul(pixel_h as usize)
        .and_then(|n| n.checked_mul(4));

    let (enc_w, enc_h) = if oriented_expected == Some(bytes.len()) {
        (oriented_w, oriented_h)
    } else if raw_expected == Some(bytes.len()) {
        (pixel_w, pixel_h)
    } else {
        return Err(format!(
            "Несовпадение размера буфера пикселей ({} байт для {}x{})",
            bytes.len(),
            oriented_w,
            oriented_h
        ));
    };

    // Create/truncate destination file cleanly and drop OS handle before WinRT opens it
    {
        fs::File::create(out_path).map_err(|e| format!("{e}"))?;
    }

    let out_file = StorageFile::GetFileFromPathAsync(&out_h)
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let out_stream = out_file
        .OpenAsync(FileAccessMode::ReadWrite)
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let _ = out_stream.SetSize(0);

    let jpeg_id = BitmapEncoder::JpegEncoderId().map_err(|e| e.message().to_string())?;
    let encoder = BitmapEncoder::CreateAsync(jpeg_id, &out_stream)
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    encoder
        .SetPixelData(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Ignore,
            enc_w,
            enc_h,
            dpi_x,
            dpi_y,
            bytes.as_slice(),
        )
        .map_err(|e| e.message().to_string())?;

    encoder
        .FlushAsync()
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    out_stream
        .FlushAsync()
        .and_then(|op| op.get())
        .map_err(|e| e.message().to_string())?;

    let _ = out_stream.Close();
    let _ = stream.Close();

    Ok(())
}
