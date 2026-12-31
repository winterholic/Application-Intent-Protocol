import {readFileSync} from "node:fs";
import {reviewSourceReceipts} from "./review-envelope.mjs";
import {planReferenceDesignations} from "../calibration-reference/reference-designations.mjs";
const mode=process.argv[2];
try{
 const request=JSON.parse(readFileSync(0,"utf8"));
 const fields=mode==="order-review"?["source","observed"]:["source","identity","designations","current","target"];
 if(!request||typeof request!=="object"||Array.isArray(request)||Object.keys(request).length!==fields.length||!fields.every(k=>Object.hasOwn(request,k)))throw new Error("BAD_REVIEW_REQUEST");
 const result=mode==="order-review"?reviewSourceReceipts(request.source,request.observed):planReferenceDesignations(request.source,request.identity,request.designations,request.current,request.target);
 process.stdout.write(JSON.stringify(result)+"\n");
}catch(e){process.stderr.write((typeof e.message==="string"&&/^[A-Z_]+$/u.test(e.message)?e.message:"REVIEW_REFUSED")+"\n");process.exitCode=1}
