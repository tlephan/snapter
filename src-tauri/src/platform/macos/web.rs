//! Asks a web server for something small, with `NSURLSession`. It uses the proxy and the certificates
//! that the Mac is set up with, and keeps nothing: no cookies and no cache.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::autoreleasepool;
use objc2_foundation::{
    ns_string, NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSString, NSURLResponse,
    NSURLSession, NSURLSessionConfiguration, NSURL,
};
use tauri::Url;

use crate::error::{AppError, AppResult};

/// The end of the name of an installer for this system.
pub const INSTALLER: &str = "_aarch64.dmg";
/// How long all of it may take.
const PATIENCE: Duration = Duration::from_secs(30);

/// The status and the body of the answer. It fails if there is none, or one of more than `limit`
/// bytes. The server learns the app's name, and nothing else about it.
pub fn get(url: &Url, limit: usize) -> AppResult<(u16, Vec<u8>)> {
    let (status, body) = autoreleasepool(|_| ask(url))
        .map_err(|why| AppError::Unavailable(format!("There was no answer ({why}).")))?;
    if body.len() > limit {
        return Err(AppError::Unavailable("The answer is too long.".into()));
    }
    Ok((status, body))
}

fn ask(url: &Url) -> Result<(u16, Vec<u8>), String> {
    let url = NSURL::URLWithString(&NSString::from_str(url.as_str())).ok_or("not an address")?;
    let request = NSMutableURLRequest::requestWithURL(&url);
    // Otherwise they have the versions of the app and of macOS in them, and the user's languages.
    request.setValue_forHTTPHeaderField(Some(ns_string!("Snapter")), ns_string!("User-Agent"));
    request.setValue_forHTTPHeaderField(Some(ns_string!("en")), ns_string!("Accept-Language"));
    let configuration = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    configuration.setTimeoutIntervalForResource(PATIENCE.as_secs_f64());
    let session = NSURLSession::sessionWithConfiguration(&configuration);

    let (sender, answer) = mpsc::channel();
    let handler = RcBlock::new(
        move |body: *mut NSData, response: *mut NSURLResponse, err: *mut NSError| {
            // SAFETY: each is null, or there until this returns.
            let (body, response, err) = unsafe { (body.as_ref(), response.as_ref(), err.as_ref()) };
            let response = response.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>());
            let _ = sender.send(match (response, err) {
                (Some(response), None) => Ok((
                    response.statusCode() as u16,
                    body.map(NSData::to_vec).unwrap_or_default(),
                )),
                (_, Some(err)) => Err(err.localizedDescription().to_string()),
                (None, None) => Err("not a web server".into()),
            });
        },
    );
    // SAFETY: the block may be called on another thread: all it has is the sender, which may be
    // used there.
    let task = unsafe { session.dataTaskWithRequest_completionHandler(&request, &handler) };
    task.resume();
    // Otherwise the session is never freed.
    session.finishTasksAndInvalidate();
    // The session gives up first, and says why.
    answer
        .recv_timeout(PATIENCE * 2)
        .unwrap_or_else(|_| Err("macOS didn't say why".into()))
}
