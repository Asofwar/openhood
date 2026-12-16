//! A single VFW compressor per recording. The installed x86 codec stays out
//! of the renderer process. Files and paths are never passed to the codec.
use super::{Encoding, Format};
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{channel, Receiver, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_PACKET: usize = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Encoder {
    child: Child,
    worker: Option<JoinHandle<()>>,
    images: Option<Sender<Vec<u8>>>,
    packets: Receiver<Result<Vec<u8>>>,
}

fn read_packet(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let size = u32::from_le_bytes(length) as usize;
    ensure!((4..=MAX_PACKET).contains(&size), "invalid VP6 picture size");
    let mut data = vec![0; size];
    reader.read_exact(&mut data)?;
    ensure!(data[0] & 0x80 == 0, "expected an independent VP6 picture");
    Ok(data)
}

fn serve(
    mut input: impl Write,
    mut output: impl Read,
    pictures: Receiver<Vec<u8>>,
    responses: Sender<Result<Vec<u8>>>,
) {
    let mut fourcc = vec![0; 4];
    let header = output
        .read_exact(&mut fourcc)
        .map(|()| fourcc)
        .context("VP6 codec handshake");
    if responses.send(header).is_err() {
        return;
    }
    while let Ok(image) = pictures.recv() {
        let result = input
            .write_all(&image)
            .context("send picture to VP6 codec")
            .and_then(|()| read_packet(&mut output));
        let failed = result.is_err();
        if responses.send(result).is_err() || failed {
            break;
        }
    }
}

impl Encoder {
    pub(super) fn open(format: &mut Format, bitrate: u32) -> Result<Self> {
        ensure!(
            cfg!(windows),
            "VP6 recording needs Windows Video for Windows"
        );
        let compat = PathBuf::from(
            std::env::var_os("OPENHOOD_MONO_COMPAT")
                .context("missing compatibility assembly path")?,
        );
        ensure!(
            compat.is_absolute(),
            "expected absolute compatibility assembly path"
        );
        let helper = compat.canonicalize()?.with_file_name("oh-vp6.exe");
        let [width, height] = format.size;
        let mut command = Command::new(helper);
        command
            .arg(width.to_string())
            .arg(height.to_string())
            .arg(((format.fps * 1000.).round() as u32).to_string())
            .arg((bitrate / 8).to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let (images, requests) = channel();
        let (responses, packets) = channel();
        let mut encoder = Self {
            child: command.spawn().context("open the x86 VFW VP6 encoder")?,
            worker: None,
            images: Some(images),
            packets,
        };
        let input = encoder.child.stdin.take().context("missing VP6 input")?;
        let output = encoder.child.stdout.take().context("missing VP6 output")?;
        encoder.worker = Some(
            thread::Builder::new()
                .name("vp6-stream".into())
                .spawn(move || serve(input, output, requests, responses))?,
        );
        let header = encoder.receive()?;
        ensure!(
            matches!(header.as_slice(), b"VP60" | b"VP61" | b"VP62"),
            "unsupported VP6 compressor output"
        );
        format.handler = header.as_slice().try_into()?;
        Ok(encoder)
    }

    fn receive(&self) -> Result<Vec<u8>> {
        self.packets
            .recv_timeout(TIMEOUT)
            .context("VP6 encoder did not respond")?
    }

    pub(super) fn picture(&self, format: &Format, rgba: &[u8]) -> Result<Vec<u8>> {
        let frame = bgr24(format.size, rgba, format.encoding == Encoding::Vp6Flv)?;
        self.images
            .as_ref()
            .context("VP6 encoder closed")?
            .send(frame)
            .map_err(|_| anyhow::anyhow!("VP6 compressor exited"))?;
        let data = self.receive()?;
        if format.encoding == Encoding::Vp6Flv {
            // Key frame + codec 4, followed by horizontal/vertical crop.
            let mut payload = Vec::with_capacity(data.len() + 2);
            payload.extend([0x14, 0]);
            payload.extend(data);
            Ok(payload)
        } else {
            Ok(data)
        }
    }

    pub(super) fn finish(mut self) -> Result<()> {
        // Closing the image channel closes stdin. Wait for ICCompressEnd and
        // ICClose before making the recording public.
        self.images.take();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait()? {
                ensure!(
                    status.success(),
                    "VP6 compressor failed on close ({status})"
                );
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "VP6 compressor timed out on close"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.images.take();
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// VFW supplies a positive-height DIB. AVI interprets VP6 in bottom-up
/// order, while Flash specifies a top-down VP6 picture.
fn bgr24([width, height]: [u32; 2], rgba: &[u8], flv: bool) -> Result<Vec<u8>> {
    let row = width as usize * 4;
    ensure!(
        row > 0 && rgba.len() == row * height as usize,
        "invalid VP6 input size"
    );
    let mut data = Vec::with_capacity(rgba.len() / 4 * 3);
    for y in 0..height as usize {
        let start = if flv { y } else { height as usize - 1 - y } * row;
        for pixel in rgba[start..start + row].chunks_exact(4) {
            data.extend([pixel[2], pixel[1], pixel[0]]);
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_keeps_one_picture_and_rejects_invalid_packets() {
        let rgba = [1, 2, 3, 255, 4, 5, 6, 255];
        assert_eq!(bgr24([1, 2], &rgba, true).unwrap(), [3, 2, 1, 6, 5, 4]);
        assert_eq!(bgr24([1, 2], &rgba, false).unwrap(), [6, 5, 4, 3, 2, 1]);
        assert!(read_packet(&mut &[255, 255, 255, 255][..]).is_err());
        assert!(read_packet(&mut &[4, 0, 0, 0, 0x80, 2, 1, 1][..]).is_err());
        assert!(read_packet(&mut &[4, 0, 0, 0, 0, 2, 1][..]).is_err());
        assert_eq!(
            read_packet(&mut &[4, 0, 0, 0, 0, 2, 1, 1][..]).unwrap(),
            [0, 2, 1, 1]
        );
    }
}
