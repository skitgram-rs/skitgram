//! Pick a local image only. TDLib sees the file after a second, explicit confirmation.
use super::*;
use crate::{MainWindow, Telegram};
use slint::ComponentHandle;

fn complete(ui: &MainWindow, epoch: i32, result: i32) {
    let g = ui.global::<Telegram>();
    if g.get_epoch() != epoch || !g.get_ready() || g.get_tab() < 2 {
        return;
    }
    match result {
        1 => g.set_confirm_photo(true),
        2 => (),
        _ => g.invoke_show_notice("Не удалось открыть фото. Попробуйте другой файл.".into()),
    }
}

#[cfg(windows)]
pub fn bind(ui: &MainWindow, path: PathBuf) {
    use std::os::windows::process::CommandExt;
    let weak = ui.as_weak();
    ui.global::<Telegram>().on_choose(move ||{
        let Some(ui)=weak.upgrade() else{return};
        let epoch=ui.global::<Telegram>().get_epoch();
        let weak=weak.clone();let path=path.clone();
        let picking=std::sync::atomic::Ordering::SeqCst;
        static BUSY:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
        if BUSY.swap(true,picking){return}
        std::thread::spawn(move||{
            let script=r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
$dialog=New-Object Windows.Forms.OpenFileDialog
$dialog.Filter='Image|*.jpg;*.jpeg;*.png'
if ($dialog.ShowDialog() -ne 'OK'){exit 2}
$src=[Drawing.Image]::FromFile($dialog.FileName)
try {
    $side=[Math]::Min($src.Width,$src.Height)
    $n=[Math]::Min($side,1024)
    $bmp=[Drawing.Bitmap]::new($n,$n)
    $g=[Drawing.Graphics]::FromImage($bmp)
    $g.DrawImage($src,[Drawing.Rectangle]::new(0,0,$n,$n),[Drawing.Rectangle]::new(($src.Width-$side)/2,($src.Height-$side)/2,$side,$side),[Drawing.GraphicsUnit]::Pixel)
    $g.Dispose()
    $bmp.Save($env:SKITGRAM_PHOTO,[Drawing.Imaging.ImageFormat]::Jpeg)
    $bmp.Dispose()
} finally { $src.Dispose() }
exit 0
"#;
            let exe=PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            let status=std::process::Command::new(exe).env("SKITGRAM_PHOTO",path)
                .creation_flags(0x08000000).args(["-STA","-NoProfile","-NonInteractive","-Command",script])
                .output().ok().and_then(|v|v.status.code());
            BUSY.store(false,picking);
            let result=match status{Some(0)=>1,Some(2)=>2,_=>-1};
            let _=weak.upgrade_in_event_loop(move |ui|complete(&ui,epoch,result));
        });
    });
}

#[cfg(target_os = "android")]
fn activity(method: &str) -> jni::errors::Result<i32> {
    let ctx = ndk_context::android_context();
    // Android owns the VM and the activity reference throughout android_main.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { jni::objects::JObject::from_raw(crate::ACTIVITY.get().cast()) };
    let value = env.call_method(&activity, method, "()I", &[]);
    if value.is_err() {
        let _ = env.exception_clear();
    }
    value?.i()
}
#[cfg(target_os = "android")]
pub fn bind(ui: &MainWindow, _path: PathBuf) {
    let weak = ui.as_weak();
    let poll = std::rc::Rc::new(slint::Timer::default());
    ui.global::<Telegram>().on_choose(move || {
        let Some(ui) = weak.upgrade() else { return };
        let epoch = ui.global::<Telegram>().get_epoch();
        if poll.running() {
            return;
        }
        if activity("pickPhoto").is_err() {
            complete(&ui, epoch, -1);
            return;
        }
        let timer = std::rc::Rc::downgrade(&poll);
        let weak = weak.clone();
        poll.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            move || {
                let state = activity("photoState").unwrap_or(-1);
                if state != 0 {
                    if let Some(t) = timer.upgrade() {
                        t.stop()
                    }
                    if let Some(ui) = weak.upgrade() {
                        complete(&ui, epoch, state)
                    }
                }
            },
        );
    });
}
#[cfg(not(any(windows, target_os = "android")))]
pub fn bind(ui: &MainWindow, _path: PathBuf) {
    let weak = ui.as_weak();
    ui.global::<Telegram>().on_choose(move || {
        if let Some(ui) = weak.upgrade() {
            complete(&ui, ui.global::<Telegram>().get_epoch(), -1)
        }
    });
}
