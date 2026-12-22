package app.skitgram.demo;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.hardware.Camera;
import android.media.*;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.io.*;
import java.nio.ByteBuffer;
import java.util.*;

@SuppressWarnings("deprecation")
final class MediaHub {
    final Activity a;
    final Handler ui=new Handler(Looper.getMainLooper());
    static final int SAVE=367;
    private File saving;
    private volatile int state=-2;
    private volatile long started;
    private volatile long retained;
    private volatile boolean paused;
    private MediaRecorder recorder;
    private Camera camera;
    private TextureView preview;
    private File output;
    private VideoWriter writer;
    private boolean video;
    private boolean stopping;
    MediaHub(Activity a){this.a=a;}
    void toast(String key) {
        ui.post(() -> Toast.makeText(a, NativeNotices.appText(a, key), Toast.LENGTH_SHORT).show());
    }
    int call(int code,String path){
        if(code==44)return activeSerial==noteSerial.get() ? noteSeconds : 0;
        if(code>=40 && code<=42){ui.post(()->copyMedia(path,code-39));return 0;}
        if(code==43){
            int request=noteSerial.get();
            ui.post(()->{
                if(request!=noteSerial.get() || note==null)return;
                rate=Math.min(2f,Math.max(1f,Float.parseFloat(path)));
                if(prepared && !pausedNote)applyRate(note);
            });
            return 0;
        }
        if(code>=31 && code<=39){
            // A queued prepare/seek for A must never operate on its successor B.
            boolean replace=code==31 || code==34 || code==35 || code>=37;
            int request=replace ? noteSerial.incrementAndGet() : noteSerial.get();
            if(code==36)seekRequested=request;
            ui.post(()->{
                if(request!=noteSerial.get())return;
                try{
                    if(code==31)stopNote(-1);
                    else if(code==36){
                        if(note!=null){
                            queuedFraction=Math.max(0,Math.min(10000,Integer.parseInt(path)));
                            seekRequested=request;
                            if(prepared && !seeking)seekNote(note);
                        }else seekRequested=-1;
                    }else if(code==32 && note!=null){
                        pausedNote=true;
                        if(prepared && note.isPlaying())note.pause();
                        dropFocus();
                    }else if(code==33 && note!=null){
                        pausedNote=false;
                        if(prepared && !seeking)startNote(note);
                    }else if(code==39)playNote(path,true,256,request,true);
                    else if(replace)playNote(path,code!=34,code>=37?640:256,request,code==38);
                }catch(Exception e){stopNote(-2);}
                finally{if(replace)activeSerial=request;}
            });
            return 0;
        }
        if(code==20)return state!=0 ? state : (int)duration();
        if(code==10||code==11){
            boolean cam=code==11;
            if(a.checkSelfPermission("android.permission.RECORD_AUDIO")!=0 || (cam && a.checkSelfPermission("android.permission.CAMERA")!=0)){
                ui.post(()->a.requestPermissions(cam?new String[]{"android.permission.RECORD_AUDIO","android.permission.CAMERA"}:new String[]{"android.permission.RECORD_AUDIO"},613));
                return -3;
            }
            state=0;started=0;retained=0;paused=false;
        }
        ui.post(()->{
            try{
                if(code==7){
                    saving=new File(path);
                    a.startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                        .setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE,saving.getName()),SAVE);
                }else if(code==10||code==11)begin(code==11,new File(path));
                else if(code==21||code==22)finish(code==21);
                else if(code==23 && recorder!=null && !paused){
                    recorder.pause();retained=duration();paused=true;
                }else if(code==24 && recorder!=null && paused && (!video || retained<59600)){
                    recorder.resume();started=SystemClock.elapsedRealtime();paused=false;
                }
            }catch(Exception ex){
                if(code>=10){finish(false);state=-1;}else{toast("app_media_open_failed");}
            }
        });
        return 0;
    }
    void save(Intent result){
        File file=saving;saving=null;
        if(file==null || result==null || result.getData()==null)return;
        new Thread(()->{
            try(InputStream in=new FileInputStream(file);OutputStream out=a.getContentResolver().openOutputStream(result.getData(),"wt")){
                byte[] buf=new byte[65536];int n;while((n=in.read(buf))!=-1)out.write(buf,0,n);
                toast("app_media_saved");
            }catch(Exception ex){toast("app_media_save_failed");}
        }).start();
    }
    // NativeActivity owns its main surface. TextureView needs an independently
    // hardware-accelerated view root and must not intercept composer gestures.
    void attachTexture(TextureView view,int side,boolean visible){
        WindowManager.LayoutParams p=new WindowManager.LayoutParams(side,side,
            WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE |
            WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,PixelFormat.TRANSLUCENT);
        p.token=a.getWindow().getDecorView().getWindowToken();
        p.gravity=Gravity.CENTER;
        if(!visible)p.alpha=.001f;
        a.getWindowManager().addView(view,p);
    }
    void detach(TextureView view){
        if(view!=null && view.getParent()!=null)try{a.getWindowManager().removeViewImmediate(view);}catch(IllegalArgumentException ignored){}
    }
    private final java.util.concurrent.atomic.AtomicInteger noteSerial = new java.util.concurrent.atomic.AtomicInteger();
    private volatile int activeSerial,seekRequested=-1;
    private volatile int progress=-1,noteSeconds;
    private boolean prepared,pausedNote,silentLoop;
    private MediaPlayer note;
    private TextureView sink;
    private AudioFocusRequest focus;
    final java.util.concurrent.atomic.AtomicReference<byte[]> frame=new java.util.concurrent.atomic.AtomicReference<>();
    int noteStatus(){
        int v=noteSerial.get();
        return activeSerial==v && seekRequested!=v ? progress : -3;
    }
    void dropFocus(){
        if(focus!=null){
            AudioFocusRequest old=focus;
            focus=null;
            a.getSystemService(AudioManager.class).abandonAudioFocusRequest(old);
        }
    }
    private float rate=1f;
    private void applyRate(MediaPlayer p){
        try{p.setPlaybackParams(p.getPlaybackParams().setSpeed(rate));}
        catch(IllegalArgumentException | IllegalStateException ignored){}
    }
    private boolean seeking;
    private int queuedFraction=-1;
    private void seekNote(MediaPlayer p){
        frame.set(null);
        seeking=true;
        p.seekTo((long)p.getDuration()*queuedFraction/10000,MediaPlayer.SEEK_CLOSEST);
        queuedFraction=-1;
    }
    void startNote(MediaPlayer p){
        if(!silentLoop && focus==null){
            AudioFocusRequest wanted=new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setOnAudioFocusChangeListener(change->{
                    if(change<0 && note==p && !pausedNote)stopNote(-1);
                },ui).build();
            if(a.getSystemService(AudioManager.class).requestAudioFocus(wanted)!=AudioManager.AUDIOFOCUS_REQUEST_GRANTED){
                stopNote(-2);
                return;
            }
            focus=wanted;
        }
        p.start();
        if(rate!=1f)applyRate(p);
    }
    void stopNote(int result){
        rate=1f;
        MediaPlayer old=note;
        note=null;
        if(old!=null)old.release();
        dropFocus();
        detach(sink);prepared=false;pausedNote=false;
        seeking=false;queuedFraction=-1;noteSeconds=0;
        sink=null;frame.set(null);progress=result;seekRequested=-1;
    }
    void playNote(String path,boolean round,int side,int request,boolean loop)throws Exception{
        stopNote(0);
        silentLoop=loop;
        MediaPlayer p=note=new MediaPlayer();
        p.setDataSource(path);
        if(loop){p.setLooping(true);p.setVolume(0,0);}
        p.setOnErrorListener((mp,w,e)->{if(note==mp)stopNote(-2);return true;});
        p.setOnCompletionListener(mp->{if(note==mp && !loop)stopNote(-1);});
        p.setOnSeekCompleteListener(mp->{
            if(note!=mp || noteSerial.get()!=request)return;
            try{
                if(queuedFraction>=0){seekNote(mp);return;}
                seeking=false;
                progress=(int)(10000L*mp.getCurrentPosition()/Math.max(1,mp.getDuration()));
                seekRequested=-1;
                if(!pausedNote && !mp.isPlaying())startNote(mp);
            }catch(RuntimeException ex){stopNote(-2);}
        });
        p.setOnPreparedListener(mp->{
            if(note!=mp || noteSerial.get()!=request)return;
            prepared=true;
            try{
                noteSeconds=Math.max(0,mp.getDuration()/1000);
                if(queuedFraction>=0)seekNote(mp);else if(!pausedNote)startNote(mp);
            }
            catch(RuntimeException ex){stopNote(-2);return;}
            // Preview frames are consumed directly, without a progress bar.
            if(loop && side==256)return;
            ui.post(new Runnable(){public void run(){
                if(note!=p || noteSerial.get()!=request)return;
                try{
                    if(!pausedNote && seekRequested!=request && p.isPlaying())
                        progress=(int)(10000L*p.getCurrentPosition()/Math.max(1,p.getDuration()));
                    ui.postDelayed(this,pausedNote?180:55);
                }catch(IllegalStateException ex){stopNote(-2);}
            }});
        });
        // No reference to the TextureView or large bitmap in a delayed task.
        ui.postDelayed(()->{if(note==p&&!prepared)stopNote(-2);},8000);
        if(!round){p.prepareAsync();return;}
        TextureView view=sink=new TextureView(a);
        view.setOpaque(false);
        view.setSurfaceTextureListener(new TextureView.SurfaceTextureListener(){
            final Bitmap bitmap=Bitmap.createBitmap(side,side,Bitmap.Config.ARGB_8888);
            // One JNI consumer. Its next getAndSet is the acknowledgement
            // that the previous array has been copied to Slint.
            final ByteBuffer[] buffers={ByteBuffer.allocate(side*side*4),ByteBuffer.allocate(side*side*4)};
            int next=0;
            public void onSurfaceTextureAvailable(SurfaceTexture t,int w,int h){
                if(note!=p)return;
                Surface surface=new Surface(t);
                try{p.setSurface(surface);p.prepareAsync();}catch(Exception e){stopNote(-2);}finally{surface.release();}
            }
            public void onSurfaceTextureUpdated(SurfaceTexture t){
                if(note!=p || noteSerial.get()!=request || frame.get()!=null || pausedNote || seekRequested==request)return;
                try{if(view.getBitmap(bitmap)==null)return;}catch(IllegalStateException e){stopNote(-2);return;}
                ByteBuffer b=buffers[next];
                b.clear();
                bitmap.copyPixelsToBuffer(b);
                next^=1;
                frame.set(b.array());
            }
            public boolean onSurfaceTextureDestroyed(SurfaceTexture t){return true;}
            public void onSurfaceTextureSizeChanged(SurfaceTexture t,int w,int h){}
        });
        attachTexture(view,side,false);
    }
    void background(){
        int request=noteSerial.incrementAndGet();
        stopNote(-1);
        activeSerial=request;
        if(recorder!=null||preview!=null)finish(false);
    }
    static void oval(View v){
        v.setOutlineProvider(new ViewOutlineProvider(){
            public void getOutline(View view,Outline out){out.setOval(0,0,view.getWidth(),view.getHeight());}
        });v.setClipToOutline(true);
    }
    void copyMedia(String path,int kind){
        try{
            android.net.Uri uri=android.net.Uri.parse("content://"+a.getPackageName()+".photo/"+UUID.randomUUID()+(kind==1?"/photo.jpg":kind==3?"/animation.gif":"/video.mp4"));
            SkitActivity.SharedPhoto.Grant grant=new SkitActivity.SharedPhoto.Grant(uri,new File(path),kind==1?"image/jpeg":kind==3?"image/gif":"video/mp4");
            SkitActivity.SharedPhoto.current=grant;
            ui.postDelayed(()->{if(SkitActivity.SharedPhoto.current==grant)SkitActivity.SharedPhoto.current=null;},300000);
            String label = NativeNotices.appText(a, "app_media_clipboard_label");
            ((ClipboardManager)a.getSystemService(Context.CLIPBOARD_SERVICE)).setPrimaryClip(ClipData.newUri(a.getContentResolver(),label,uri));
        }catch(Exception e){toast("app_media_copy_failed");}
    }
    long duration(){
        long t=started;
        return retained+(paused||t==0?0:Math.max(0,SystemClock.elapsedRealtime()-t));
    }
    void begin(boolean cam,File dest)throws Exception{
        video=cam;output=dest;stopping=false;
        if(!video){startMic(dest);return;}
        Camera.CameraInfo info=new Camera.CameraInfo();int index=0;
        for(int i=0;i<Camera.getNumberOfCameras();i++){
            Camera.getCameraInfo(i,info);
            if(info.facing==Camera.CameraInfo.CAMERA_FACING_FRONT){index=i;break;}
        }
        Camera.getCameraInfo(index,info);
        boolean front=info.facing==Camera.CameraInfo.CAMERA_FACING_FRONT;
        int angle=a.getWindowManager().getDefaultDisplay().getRotation()*90;
        final int rotation=front?(info.orientation+angle)%360:(info.orientation+360-angle)%360;
        camera=Camera.open(index);camera.setDisplayOrientation(front?(360-rotation)%360:rotation);
        Camera.Parameters params=camera.getParameters();
        Camera.Size best=null;int diff=Integer.MAX_VALUE;
        for(Camera.Size size:params.getSupportedPreviewSizes()){
            int score=Math.abs(size.width-640)+Math.abs(size.height-480);
            if(score<diff){diff=score;best=size;}
        }
        if(best==null)throw new IOException();
        final int w=best.width,h=best.height;
        params.setPreviewSize(w,h);params.setPreviewFormat(ImageFormat.NV21);
        camera.setParameters(params);
        int side=(int)(Math.min(a.getResources().getDisplayMetrics().widthPixels,a.getResources().getDisplayMetrics().heightPixels)*0.68);
        preview=new TextureView(a);oval(preview);
        preview.setOpaque(false);preview.setScaleX(.75f);preview.setScaleY(.75f);preview.setAlpha(.02f);
        preview.setSurfaceTextureListener(new TextureView.SurfaceTextureListener(){
            public void onSurfaceTextureAvailable(SurfaceTexture t,int width,int height){
                if(camera==null||preview==null||preview.getSurfaceTexture()!=t)return;
                try{
                    int pw=rotation%180==0?w:h,ph=rotation%180==0?h:w;
                    Matrix matrix=new Matrix();matrix.setScale(Math.max(1,pw/(float)ph),Math.max(1,ph/(float)pw),width/2f,height/2f);
                    preview.setTransform(matrix);camera.setPreviewTexture(t);
                    writer=new VideoWriter(dest,w,h,rotation);
                    camera.setPreviewCallbackWithBuffer((data,source)->{
                        if(source!=camera||writer==null||data==null)return;
                        try{
                            if(!paused&&started!=0)writer.push(data,duration()*1000L);
                            source.addCallbackBuffer(data);
                        }catch(Exception ex){finish(false);state=-1;}
                    });
                    for(int i=0;i<3;i++)camera.addCallbackBuffer(new byte[w*h*3/2]);
                    camera.startPreview();
                    startMic(writer.audio);
                    preview.animate().scaleX(1).scaleY(1).alpha(1).setDuration(220);
                    ui.postDelayed(new Runnable(){public void run(){
                        if(output!=dest||writer==null||stopping)return;
                        if(duration()>=59600 && !paused){
                            try{recorder.pause();retained=duration();paused=true;}catch(Exception ex){finish(false);state=-1;}
                        }else ui.postDelayed(this,100);
                    }},100);
                }catch(Exception ex){finish(false);state=-1;}
            }
            public boolean onSurfaceTextureDestroyed(SurfaceTexture t){return true;}
            public void onSurfaceTextureSizeChanged(SurfaceTexture t,int w,int h){}
            public void onSurfaceTextureUpdated(SurfaceTexture t){}
        });
        attachTexture(preview,side,true);
        ui.postDelayed(()->{if(output==dest && camera!=null && started==0){finish(false);state=-1;}},5000);
    }
    void startMic(File file)throws IOException{
        recorder=new MediaRecorder();
        recorder.setAudioSource(MediaRecorder.AudioSource.MIC);
        recorder.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4);
        recorder.setAudioEncoder(MediaRecorder.AudioEncoder.AAC);
        recorder.setAudioChannels(1);recorder.setAudioSamplingRate(44100);recorder.setAudioEncodingBitRate(96000);
        recorder.setOutputFile(file.getAbsolutePath());recorder.prepare();recorder.start();
        started=SystemClock.elapsedRealtime();
    }
    void finish(boolean send){
        if(stopping)return;
        stopping=true;
        int ms=(int)duration();retained=ms;started=0;
        if(camera!=null){
            try{camera.setPreviewCallbackWithBuffer(null);camera.stopPreview();}catch(Exception ignored){}
            camera.release();camera=null;
        }
        if(preview!=null){
            TextureView view=preview;preview=null;
            view.animate().alpha(0).scaleX(.7f).scaleY(.7f).setDuration(165).withEndAction(()->{
                detach(view);
            });
        }
        boolean ok=send&&ms>=400&&recorder!=null;
        if(recorder!=null){
            try{recorder.stop();}catch(Exception ex){ok=false;}
            recorder.release();recorder=null;
        }
        final VideoWriter job=writer;writer=null;
        final boolean keep=ok;final File dest=output;
        if(job==null){if(!keep && dest!=null)dest.delete();state=keep?-ms:-2;return;}
        new Thread(()->{
            boolean done=false;
            try{job.end(keep);done=keep;}catch(Exception ignored){}
            if(!done)dest.delete();
            if(output==dest)state=done?-Math.min(ms,60000):keep?-1:-2;
        }).start();
    }

    // Camera preview is NV21. Center-crop and rotate before encoding, so the file itself is square.
    static final class VideoWriter {
        final File dest,audio,silent;
        MediaCodec codec;
        MediaMuxer mux;
        int track=-1;
        final int width,height,rotation;
        final int[] pixels=new int[480*480];
        final byte[] frame=new byte[480*480*3/2];
        boolean planar;
        long last=-50000;
        VideoWriter(File dest,int w,int h,int rotation)throws Exception{
            this.dest=dest;audio=new File(dest+".m4a");silent=new File(dest+".video");width=w;height=h;this.rotation=rotation;
            for(int y=0;y<480;y++)for(int x=0;x<480;x++){
                int edge=Math.min(w,h);
                int u=x*edge/480,v=y*edge/480;
                int sx=rotation==90?v:rotation==180?edge-1-u:rotation==270?edge-1-v:u;
                int sy=rotation==90?edge-1-u:rotation==180?edge-1-v:rotation==270?u:v;
                pixels[y*480+x]=(sy+(h-edge)/2)*w+sx+(w-edge)/2;
            }
            try{
                codec=MediaCodec.createEncoderByType("video/avc");
                int color=0;
                for(int fmt:codec.getCodecInfo().getCapabilitiesForType("video/avc").colorFormats){
                    if(fmt==19)color=19;
                    if(fmt==21){color=21;break;}
                }
                if(color==0)throw new IOException("YUV420 unavailable");
                planar=color==19;
                MediaFormat format=MediaFormat.createVideoFormat("video/avc",480,480);
                format.setInteger(MediaFormat.KEY_COLOR_FORMAT,color);
                format.setInteger(MediaFormat.KEY_BIT_RATE,1250000);
                format.setInteger(MediaFormat.KEY_FRAME_RATE,24);
                format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL,1);
                codec.configure(format,null,null,MediaCodec.CONFIGURE_FLAG_ENCODE);codec.start();
                mux=new MediaMuxer(silent.getPath(),MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
            }catch(Exception e){try{if(codec!=null)codec.release();}finally{silent.delete();audio.delete();}throw e;}
        }
        void push(byte[] data,long time)throws IOException{
            if(time-last<39000||time>=60000000)return;
            drain(false);
            int i=codec.dequeueInputBuffer(0);if(i<0)return;
            final int plane=480*480;
            for(int n=0;n<plane;n++)frame[n]=data[pixels[n]];
            int p=0;
            for(int y=0;y<480;y+=2)for(int x=0;x<480;x+=2){
                int pos=pixels[y*480+x],uv=width*height+(pos/width/2)*width+(pos%width&~1);
                frame[plane+(planar?p:2*p)]=data[uv+1];
                frame[plane+(planar?plane/4+p:2*p+1)]=data[uv];p++;
            }
            ByteBuffer in=codec.getInputBuffer(i);in.clear();in.put(frame);
            codec.queueInputBuffer(i,0,frame.length,time,0);last=time;
        }
        void drain(boolean finishing)throws IOException{
            MediaCodec.BufferInfo info=new MediaCodec.BufferInfo();
            for(int attempt=0;attempt<120;attempt++){
                int i=codec.dequeueOutputBuffer(info,finishing?15000:0);
                if(i==MediaCodec.INFO_TRY_AGAIN_LATER){if(finishing)continue;return;}
                if(i==MediaCodec.INFO_OUTPUT_FORMAT_CHANGED){track=mux.addTrack(codec.getOutputFormat());mux.start();}
                if(i<0)continue;
                if(info.size>0&&(info.flags&MediaCodec.BUFFER_FLAG_CODEC_CONFIG)==0)mux.writeSampleData(track,codec.getOutputBuffer(i),info);
                codec.releaseOutputBuffer(i,false);
                if((info.flags&MediaCodec.BUFFER_FLAG_END_OF_STREAM)!=0)return;
            }
            if(finishing)throw new IOException("Encoder timeout");
        }
        void end(boolean keep)throws Exception{
            try{
                if(!keep)return;
                drain(false);
                int i=codec.dequeueInputBuffer(250000);if(i<0)throw new IOException();
                codec.queueInputBuffer(i,0,0,last+1000,MediaCodec.BUFFER_FLAG_END_OF_STREAM);
                drain(true);mux.stop();mux.release();mux=null;
                merge();
            }finally{
                try{codec.release();}finally{
                    try{if(mux!=null)mux.release();}finally{silent.delete();audio.delete();}
                }
            }
        }
        void merge()throws IOException{
            MediaExtractor[] sources={new MediaExtractor(),new MediaExtractor()};
            MediaMuxer out=new MediaMuxer(dest.getPath(),MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
            try{
                int[] tracks=new int[2];
                for(int i=0;i<2;i++){
                    sources[i].setDataSource((i==0?silent:audio).getPath());
                    sources[i].selectTrack(0);tracks[i]=out.addTrack(sources[i].getTrackFormat(0));
                }
                out.start();
                ByteBuffer buf=ByteBuffer.allocateDirect(1048576);
                MediaCodec.BufferInfo info=new MediaCodec.BufferInfo();
                while(true){
                    long t=sources[0].getSampleTime(),u=sources[1].getSampleTime();
                    if(t<0&&u<0)break;
                    int i=t<0||u>=0&&u<t?1:0;MediaExtractor src=sources[i];
                    buf.clear();int n=src.readSampleData(buf,0);if(n<0)break;
                    info.set(0,n,src.getSampleTime(),src.getSampleFlags()&1);
                    out.writeSampleData(tracks[i],buf,info);src.advance();
                }
                out.stop();
            }finally{out.release();for(MediaExtractor source:sources)source.release();}
        }
    }
}