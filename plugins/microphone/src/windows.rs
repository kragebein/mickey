use super::{Devices, Frame};
use std::collections::VecDeque;
use wasapi::{
    AudioCaptureClient, AudioClient, AudioRenderClient, DeviceEnumerator, Direction, Handle,
    SampleType, StreamMode, WaveFormat, initialize_mta,
};

fn endpoints(dir: Direction) -> Result<Vec<(String, String)>, String> {
    let _ = initialize_mta();
    let list = DeviceEnumerator::new()
        .and_then(|e| e.get_device_collection(dir))
        .map_err(|e| e.to_string())?;
    let mut items = vec![];
    for i in 0..list.get_nbr_devices().map_err(|e| e.to_string())? {
        let dev = list.get_device_at_index(i).map_err(|e| e.to_string())?;
        items.push((
            dev.get_id().map_err(|e| e.to_string())?,
            dev.get_friendlyname().map_err(|e| e.to_string())?,
        ));
    }
    Ok(items)
}
pub fn devices() -> Result<Devices, String> {
    let mut mics = endpoints(Direction::Capture)?;
    mics.retain(|(_, n)| !n.to_ascii_lowercase().contains("vb-audio virtual cable"));
    // Never fall back to the system speakers if the cable is missing.
    let cables: Vec<_> = endpoints(Direction::Render)?
        .into_iter()
        .filter(|(_, n)| {
            let n = n.to_ascii_lowercase();
            n.starts_with("cable input (") && n.contains("vb-audio virtual cable")
        })
        .collect();
    Ok(Devices {
        mics,
        output: match cables.as_slice() {
            [(id, _)] => Some(id.clone()),
            _ => None,
        },
    })
}
fn client(id: &str, dir: Direction) -> Result<(AudioClient, Handle), String> {
    let _ = initialize_mta();
    let mut client = DeviceEnumerator::new()
        .and_then(|e| e.get_device(id))
        .and_then(|d| d.get_iaudioclient())
        .map_err(|e| e.to_string())?;
    let fmt = WaveFormat::new(16, 16, SampleType::Int, 48000, 2, None);
    client
        .initialize_client(
            &fmt,
            dir,
            StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: 200_000,
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    let wake = client.set_get_eventhandle().map_err(|e| e.to_string())?;
    Ok((client, wake))
}
pub struct Capture {
    _client: AudioClient,
    input: AudioCaptureClient,
    wake: Handle,
    queue: VecDeque<u8>,
}
impl Capture {
    pub fn open(id: &str) -> Result<Self, String> {
        if !devices()?.mics.iter().any(|(k, _)| k == id) {
            return Err("Selected microphone disconnected".into());
        }
        let (client, wake) = client(id, Direction::Capture)?;
        let input = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
        client.start_stream().map_err(|e| e.to_string())?;
        Ok(Self {
            _client: client,
            input,
            wake,
            queue: VecDeque::new(),
        })
    }
    pub fn read(&mut self, frame: &mut Frame) -> Result<bool, String> {
        while self.queue.len() < frame.len() {
            self.input
                .read_from_device_to_deque(&mut self.queue)
                .map_err(|e| e.to_string())?;
            if self.queue.len() < frame.len() && self.wake.wait_for_event(60).is_err() {
                return Ok(false);
            }
        }
        for (dst, b) in frame
            .iter_mut()
            .zip(self.queue.drain(..std::mem::size_of::<Frame>()))
        {
            *dst = b
        }
        Ok(true)
    }
}
pub struct Output {
    client: AudioClient,
    render: AudioRenderClient,
    wake: Handle,
}
impl Output {
    pub fn open() -> Result<Self, String> {
        let cable = devices()?
            .output
            .ok_or("Install VB-CABLE on this PC to receive a microphone")?;
        let default_output = DeviceEnumerator::new()
            .and_then(|e| e.get_default_device(Direction::Render))
            .and_then(|device| device.get_id())
            .map_err(|e| e.to_string())?;
        if default_output == cable {
            return Err("Select your normal speakers or headphones as the Windows default output so game audio stays out of the shared microphone.".into());
        }
        let (client, wake) = client(&cable, Direction::Render)?;
        let render = client.get_audiorenderclient().map_err(|e| e.to_string())?;
        client.start_stream().map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            render,
            wake,
        })
    }
    pub fn write(&mut self, frame: &Frame) -> Result<(), String> {
        while self
            .client
            .get_available_space_in_frames()
            .map_err(|e| e.to_string())?
            < 240
        {
            self.wake.wait_for_event(500).map_err(|e| e.to_string())?;
        }
        self.render
            .write_to_device(frame, None)
            .map_err(|e| e.to_string())
    }
}
