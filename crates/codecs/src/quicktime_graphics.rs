//! Native QuickTime graphics video: Animation (16/24/32-bit RLE) and PNG.
//! No external converter is needed for these transparent MOV formats.
//!
//! RLE bitstream layout implemented from the independently documented format:
//! https://wiki.multimedia.cx/index.php/Apple_QuickTime_RLE.
//! PNG samples are decoded by the existing bounded FilmCraft still-image decoder.

use filmcraft_frame::VideoFrame;
use filmcraft_isobmff::SampleEntry;
use crate::{CodecError, Result};
use crate::video::{VideoDecoder, DecodedFrame};

const RGBA_LIMIT:usize=256*1024*1024;
fn invalid()->CodecError {CodecError::Decode("Invalid or truncated QuickTime Animation sample".into())}
fn frame_len(w:u32,h:u32)->Result<usize>{
    let len=(w as usize).checked_mul(h as usize).and_then(|x|x.checked_mul(4)).filter(|&x|x>0&&x<=RGBA_LIMIT);
    len.ok_or_else(||CodecError::Unsupported("QuickTime graphics frame exceeds the decoded size limit".into()))
}
fn take<'a>(data:&'a [u8],pos:&mut usize,n:usize)->Result<&'a [u8]>{
    let end=pos.checked_add(n).ok_or_else(invalid)?;
    let part=data.get(*pos..end).ok_or_else(invalid)?;
    *pos=end;Ok(part)
}
fn byte(data:&[u8],pos:&mut usize)->Result<u8>{Ok(take(data,pos,1)?[0])}
fn word(data:&[u8],pos:&mut usize)->Result<u16>{let b=take(data,pos,2)?;Ok(u16::from_be_bytes([b[0],b[1]]))}
fn pixel(bytes:&[u8],depth:u16)->[u8;4]{
    match depth{
        32=>[bytes[1],bytes[2],bytes[3],bytes[0]],
        24=>[bytes[0],bytes[1],bytes[2],255],
        _=>{let n=u16::from_be_bytes([bytes[0],bytes[1]]);
            let expand=|v:u16|{let v=(v&31) as u8;(v<<3)|(v>>2)};
            [expand(n>>10),expand(n>>5),expand(n),255]}
    }
}
struct AnimationDecoder { w:u32,h:u32,depth:u16,previous:Option<Vec<u8>> }
impl AnimationDecoder{
    fn new(w:u32,h:u32,depth:u16)->Result<Self>{
        frame_len(w,h)?;
        if !matches!(depth,16|24|32){return Err(CodecError::Unsupported(format!("QuickTime Animation {depth}-bit palette video")));}
        Ok(Self{w,h,depth,previous:None})
    }
    fn picture(&mut self,data:&[u8])->Result<VideoFrame>{
        if data.len()<8{
            return self.previous.as_ref().map(|rgba|VideoFrame::rgba8(self.w,self.h,rgba.clone())).ok_or_else(invalid);
        }
        let w=self.w as usize;let h=self.h as usize;
        let first=self.previous.is_none();
        let mut rgba=self.previous.clone().unwrap_or_else(||vec![0;w*h*4]);
        let mut pos=4usize;
        let header=word(data,&mut pos)?;
        let (start,lines)=if header&8!=0{
            let start=word(data,&mut pos)? as usize;let _=word(data,&mut pos)?;
            let lines=word(data,&mut pos)? as usize;let _=word(data,&mut pos)?;
            (start,lines)
        }else{(0,h)};
        let end=start.checked_add(lines).filter(|&n|n<=h).ok_or_else(invalid)?;
        if first&&(start!=0||end!=h){return Err(invalid());}
        let stride=(self.depth/8) as usize;
        for y in start..end{
            let skip=byte(data,&mut pos)?;
            if skip==0{if first{return Err(invalid());}break;}
            let mut x=(skip-1) as usize;
            if x>w||(first&&x!=0){return Err(invalid());}
            loop{
                let code=byte(data,&mut pos)? as i8;
                if code == -1 {if first&&x!=w{return Err(invalid());}break;}
                if code==0{
                    let skip=byte(data,&mut pos)?;
                    if skip==0{return Err(invalid());}
                    if first&&skip!=1{return Err(invalid());}
                    x=x.checked_add((skip-1) as usize).filter(|&n|n<=w).ok_or_else(invalid)?;
                    continue;
                }
                let count=usize::from(code.unsigned_abs());
                let next=x.checked_add(count).filter(|&n|n<=w).ok_or_else(invalid)?;
                if code>0{
                    let raw=take(data,&mut pos,count*stride)?;
                    for (j,chunk) in raw.chunks_exact(stride).enumerate(){
                        let offset=(y*w+x+j)*4;
                        rgba[offset..offset+4].copy_from_slice(&pixel(chunk,self.depth));
                    }
                }else{
                    let px=pixel(take(data,&mut pos,stride)?,self.depth);
                    for j in x..next{let offset=(y*w+j)*4;rgba[offset..offset+4].copy_from_slice(&px);}
                }
                x=next;
            }
        }
        self.previous=Some(rgba.clone());Ok(VideoFrame::rgba8(self.w,self.h,rgba))
    }
}
impl VideoDecoder for AnimationDecoder{
    fn decode(&mut self,sample:&[u8],pts:i64)->Result<Vec<DecodedFrame>>{
        Ok(vec![DecodedFrame{pts,frame:self.picture(sample)?,draft:false}])
    }
    fn flush(&mut self)->Vec<DecodedFrame>{Vec::new()}
    fn reset(&mut self){self.previous=None;}
    fn name(&self)->&str{"QuickTime Animation"}
    // Delta samples depend on a previous picture; use container sync points.
}
struct PngDecoder { w:u32,h:u32 }
impl VideoDecoder for PngDecoder{
    fn decode(&mut self,sample:&[u8],pts:i64)->Result<Vec<DecodedFrame>>{
        if !sample.starts_with(b"\x89PNG\r\n\x1a\n"){return Err(CodecError::Decode("Invalid QuickTime PNG sample".into()));}
        // IHDR is mandatory and precedes allocation. Use the declared video dimensions
        // as a second bound if a sample contains a corrupt or mismatched size.
        let d=sample.get(16..24).ok_or_else(||CodecError::Decode("Truncated QuickTime PNG sample".into()))?;
        let w=u32::from_be_bytes([d[0],d[1],d[2],d[3]]);let h=u32::from_be_bytes([d[4],d[5],d[6],d[7]]);
        frame_len(w,h)?;
        if (w,h)!=(self.w,self.h){return Err(CodecError::Decode("QuickTime PNG sample dimensions differ from track".into()));}
        let r=filmcraft_media::still::decode_raster("frame.png",sample).map_err(|e|CodecError::Decode(e.to_string()))?;
        if (r.width,r.height)!=(w,h){return Err(CodecError::Decode("QuickTime PNG decoded dimensions differ".into()));}
        Ok(vec![DecodedFrame{pts,frame:VideoFrame::rgba8(w,h,r.rgba),draft:false}])
    }
    fn flush(&mut self)->Vec<DecodedFrame>{Vec::new()}
    fn reset(&mut self){}
    fn name(&self)->&str{"QuickTime PNG"}
    fn intra_only(&self)->bool{true}
}
pub fn factory(e:&SampleEntry)->Option<Result<Box<dyn VideoDecoder>>>{
    let v=e.video.as_ref()?;
    let (w,h)=(u32::from(v.width),u32::from(v.height));
    match &e.format.0{
        b"rle "=>Some(AnimationDecoder::new(w,h,v.depth).map(|d|Box::new(d) as Box<dyn VideoDecoder>)),
        b"png "=>Some(frame_len(w,h).map(|_|Box::new(PngDecoder{w,h}) as Box<dyn VideoDecoder>)),
        _=>None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_media::FrameRequest;
    // Original 16x16, 3-frame graphics made from synthetic RGBA pixels with
    // FFmpeg's qtrle, png and prores_ks encoders; no third-party media assets.
    // Left 5 pixels have alpha 0, next 5 have alpha 128, right 6 have alpha 255.
    // Frame 2 has alpha 200 at (6,4); frame 3 returns to the initial pixels.
    const ANIMATION_MOV:&str=concat!(
        "00000014667479707174202000000200717420200000000877696465000001546d64617400000117000001fb00dc1e5afb80dc1e5afaffdc1e5aff01",
        "fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e",
        "5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb",
        "00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5a",
        "faffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00dc1e5afb80dc1e5afaffdc1e5aff01fb00",
        "dc1e5afb80dc1e5afaffdc1e5aff00000000180008000400000001000005fcc8dc1e5a0009ff000000001d00080004000000010000050100dc1e5afb",
        "80dc1e5a0007ff00000002d16d6f6f760000006c6d766864000000000000000000000000000003e80000007d00010000010000000000000000000000",
        "000100000000000000000000000000000001000000000000000000000000000040000000000000000000000000000000000000000000000000000000",
        "000000020000023d7472616b0000005c746b686400000003000000000000000000000001000000000000007d00000000000000000000000000000000",
        "000100000000000000000000000000000001000000000000000000000000000040000000001000000010000000000024656474730000001c656c7374",
        "00000000000000010000007d0000000000010000000001b56d646961000000206d64686400000000000000000000000000003000000006007fff0000",
        "0000002d68646c72000000006d686c72766964650000000000000000000000000c566964656f48616e646c6572000001606d696e6600000014766d68",
        "640000000100000000000000000000002c68646c720000000064686c7275726c200000000000000000000000000b4461746148616e646c6572000000",
        "2464696e660000001c6472656600000000000000010000000c75726c2000000001000000f47374626c00000070737473640000000000000001000000",
        "60726c652000000000000000010000000046464d500000020000000200001000100048000000480000000000000001134c61766336312e31392e3130",
        "31207174726c650000000000000000000000000020ffff0000000a6669656c0100000000187374747300000000000000010000000300000200000000",
        "14737473730000000000000001000000010000001c737473630000000000000001000000010000000300000001000000207374737a00000000000000",
        "000000000300000117000000180000001d000000147374636f000000000000000100000024000000207564746100000018a9737772000c55c44c6176",
        "6636312e372e313033",
    );
    const PNG_MOV:&str=concat!(
        "00000014667479707174202000000200717420200000000877696465000001586d64617489504e470d0a1a0a0000000d494844520000001000000010",
        "08060000001ff3ff610000000970485973000000000000000100847917730000002049444154789c63b82317c580053760c1ffb1616c9a470d183560",
        "d480216900009151dbb0d4d8f1a90000000049454e44ae42608289504e470d0a1a0a0000000d49484452000000100000001008060000001ff3ff6100",
        "00000970485973000000000000000100847917730000002649444154789c63b82317c580053760c1ffb1616c9a87810127d0f010f4c2a801a306906c",
        "00005ddcdd50aa492e820000000049454e44ae42608289504e470d0a1a0a0000000d49484452000000100000001008060000001ff3ff610000000970",
        "485973000000000000000100847917730000002049444154789c63b82317c580053760c1ffb1616c9a470d183560d480216900009151dbb0d4d8f1a9",
        "0000000049454e44ae426082000002bd6d6f6f760000006c6d766864000000000000000000000000000003e80000007d000100000100000000000000",
        "000000000001000000000000000000000000000000010000000000000000000000000000400000000000000000000000000000000000000000000000",
        "0000000000000002000002297472616b0000005c746b686400000003000000000000000000000001000000000000007d000000000000000000000000",
        "00000000000100000000000000000000000000000001000000000000000000000000000040000000001000000010000000000024656474730000001c",
        "656c737400000000000000010000007d0000000000010000000001a16d646961000000206d6468640000000000000000000000000000300000000600",
        "7fff00000000002d68646c72000000006d686c72766964650000000000000000000000000c566964656f48616e646c65720000014c6d696e66000000",
        "14766d68640000000100000000000000000000002c68646c720000000064686c7275726c200000000000000000000000000b4461746148616e646c65",
        "720000002464696e660000001c6472656600000000000000010000000c75726c2000000001000000e07374626c000000707374736400000000000000",
        "0100000060706e672000000000000000010000000046464d500000020000000200001000100048000000480000000000000001114c61766336312e31",
        "392e31303120706e6700000000000000000000000000000020ffff0000000a6669656c01000000001873747473000000000000000100000003000002",
        "000000001c737473630000000000000001000000010000000300000001000000207374737a0000000000000000000000030000006e00000074000000",
        "6e000000147374636f000000000000000100000024000000207564746100000018a9737772000c55c44c61766636312e372e313033",
    );
    const PRORES_MOV:&str=concat!(
        "00000014667479707174202000000200717420200000000877696465000003836d6461740000012869637066009400014c61766300100010c0000202",
        "020200030404040404040404040404040404040404040404040404040404040404040405040404040404050504040404040505060404040405050607",
        "040404040506070704040404040404040404040404040404040404040404040404040404040404050404040404040505040404040405050604040404",
        "050506070404040405060707400000008c00013000824004000300020003085e30ee3005148c0026028097f5f2801301404bfaf9400980a025fd7ca0",
        "04c05012febe50026028097f5f2801301404bfaf9400980a025fd7ca004c05012febe50026028097f5f2801301404bfaf9400980a025fd7ca004c050",
        "12febe50026028097f5f2801301404bfaf9400980a025fd7ca004c05012febe50000012b69637066009400014c61766300100010c000020202020003",
        "040404040404040404040404040404040404040404040404040404040404040504040404040405050404040404050506040404040505060704040404",
        "050607070404040404040404040404040404040404040404040404040404040404040405040404040404050504040404040505060404040405050607",
        "0404040405060707400000008f00013000854004000300020003085e30ee3005148c0026028097f5f2801301404bfaf9400980a025fd7ca004c05012",
        "febe5001f23c87b7ae0dfd7ca004c05012febe50026028097f5f2801301404bfaf9400980a025fd7ca004c05012febe50026028097f5f2801301404b",
        "faf9400980a025fd7ca004c05012febe50026028097f5f2801301404bfaf940000012869637066009400014c61766300100010c00002020202000304",
        "040404040404040404040404040404040404040404040404040404040404050404040404040505040404040405050604040404050506070404040405",
        "060707040404040404040404040404040404040404040404040404040404040404040504040404040405050404040404050506040404040505060704",
        "04040405060707400000008c00013000824004000300020003085e30ee3005148c0026028097f5f2801301404bfaf9400980a025fd7ca004c05012fe",
        "be50026028097f5f2801301404bfaf9400980a025fd7ca004c05012febe50026028097f5f2801301404bfaf9400980a025fd7ca004c05012febe5002",
        "6028097f5f2801301404bfaf9400980a025fd7ca004c05012febe5000002bd6d6f6f760000006c6d766864000000000000000000000000000003e800",
        "00007d000100000100000000000000000000000001000000000000000000000000000000010000000000000000000000000000400000000000000000",
        "0000000000000000000000000000000000000000000002000002297472616b0000005c746b6864000000030000000000000000000000010000000000",
        "00007d000000000000000000000000000000000001000000000000000000000000000000010000000000000000000000000000400000000010000000",
        "10000000000024656474730000001c656c737400000000000000010000007d0000000000010000000001a16d646961000000206d6468640000000000",
        "0000000000000000003000000006007fff00000000002d68646c72000000006d686c72766964650000000000000000000000000c566964656f48616e",
        "646c65720000014c6d696e6600000014766d68640000000100000000000000000000002c68646c720000000064686c7275726c200000000000000000",
        "000000000b4461746148616e646c65720000002464696e660000001c6472656600000000000000010000000c75726c2000000001000000e07374626c",
        "00000070737473640000000000000001000000606170346800000000000000010000000046464d500000020000000200001000100048000000480000",
        "000000000001174c61766336312e31392e3130312070726f7265735f6b7300000000000000000020ffff0000000a6669656c01000000001873747473",
        "000000000000000100000003000002000000001c737473630000000000000001000000010000000300000001000000207374737a0000000000000000",
        "00000003000001280000012b00000128000000147374636f000000000000000100000024000000207564746100000018a9737772000c55c44c617666",
        "36312e372e313033",
    );
    fn verify(data:&str,tolerance:u8,codec:&str){
        let bytes:Vec<u8>=data.as_bytes().chunks_exact(2).map(|p|u8::from_str_radix(std::str::from_utf8(p).unwrap(),16).unwrap()).collect();
        let movie=crate::open_bytes("test.mov",bytes.into()).unwrap();
        let info=movie.info().video.as_ref().unwrap();
        assert_eq!((info.width,info.height),(16,16));
        assert!(info.has_alpha);
        assert!(info.codec.contains(codec),"{:?}",info.codec);
        let rate=movie.info().frame_rate();
        let alpha=|index:i64,x:usize,y:usize|{
            let f=movie.video_frame(FrameRequest::full(rate.tick_of(index))).unwrap();
            f.to_rgba8()[(y*16+x)*4+3]
        };
        assert!(alpha(0,0,0)<=tolerance);
        assert!(alpha(0,7,0).abs_diff(128)<=tolerance);
        assert!(alpha(0,15,0).abs_diff(255)<=tolerance);
        assert!(alpha(1,6,4).abs_diff(200)<=tolerance);
        assert!(alpha(2,6,4).abs_diff(128)<=tolerance);
        assert!(alpha(0,6,4).abs_diff(128)<=tolerance,"seeking backward restores the previous image");
    }
    #[test]
    fn transparent_mov_animation_and_png_native_decoding(){
        verify(ANIMATION_MOV,0,"QuickTime Animation");
        verify(PNG_MOV,0,"QuickTime PNG");
        verify(PRORES_MOV,3,"ProRes 4444");
    }
    #[test]
    fn transparent_mov_animation_rejects_truncated_and_oversized_samples(){
        assert!(AnimationDecoder::new(65535,65535,32).is_err());
        let mut d=AnimationDecoder::new(16,16,32).unwrap();
        assert!(d.decode(&[0;7],0).is_err());
        assert!(d.decode(&[0,0,0,9,0,0,1,127,0],0).is_err());
        assert!(d.previous.is_none());
    }
}
