"""Only original synthetic tiny test images/documents."""
import io
from PIL import Image,ImageDraw
from reportlab.pdfgen import canvas
from reportlab.lib.colors import Color
def png(size=(96,64)):
    im=Image.new("RGB",size)
    w,h=size
    d=ImageDraw.Draw(im)
    d.rectangle((0,0,w//2-1,h//2-1),fill=(255,0,0))
    d.rectangle((w//2,0,w-1,h//2-1),fill=(0,255,0))
    d.rectangle((0,h//2,w//2-1,h-1),fill=(0,0,255))
    d.rectangle((w//2,h//2,w-1,h-1),fill=(255,255,255))
    f=io.BytesIO()
    im.save(f,format="PNG")
    return f.getvalue()
def pdf(pages=2,size=(200,100)):
    f=io.BytesIO()
    c=canvas.Canvas(f,pagesize=size,invariant=1,pageCompression=0)
    for i in range(pages):
        c.setFont("Helvetica",12)
        c.drawString(12,size[1]-18,("Synthetic page %d"%(i+1)))
        c.setFillColor(Color(1,0,0) if i%2==0 else Color(0,0,1))
        c.rect(20,12,40,32,fill=1,stroke=0)
        c.setFillColor(Color(0,0,0))
        c.showPage()
    c.save()
    return f.getvalue()
