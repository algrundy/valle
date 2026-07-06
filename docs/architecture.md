# Gumpla - Data Intelligence

Over the past few months I've been working on a data intelligence platform. A system to bring disparate data into a coherent picture.

My tests mainly focus on 10 questions I have around the world around me. A mechanical interest in understand a holistic picture as
to why things happen. FEC, SEC, Legislation, BLM (the government org, not the advocacy org), GSA, and various OIG orgs. There are 
state level agencies sprinkled in there. Such things as business data. I can currently ingest a lot of it. A day or two ago I was
ingesting quarterly SEC bulk data. On my desktop it is more limited but between Having 3 very different data pieces, joining them 
with my DSL gumpla language and compiling an 11 million line csv to then put it in Clickhouse I clocked it at ~14 minutes. So the 
breakdown total was processing around 742K pieces of data a minute. 

There is room for improvement, but it was a good real world reminder of the importance of Big O. Algorithms matter a lot for time
and energy costs.

Initially I called this project Oliver, then Gumshoe, then into settling on Gumpla, a play on gumshoe + gunpla.

Over the iterations I came on the shape below, its a sketch, I diagramed it on Linux and I didn't have that
adobe niceness. 

![gumpla architecture](gumpla-exported.png)

Not the prettiest, however I feel it conveys the general meaning and shape. In this document I want to go over the rational and pieces of it.


## Gumware
Gumware is the gui front end, the driver seat to the system in a sense. I initially wrote one in Next.js. It worked well enough.
I ultimately didn't want to maintain it because I found js/ts to be spaghetti in many ways. Looking at it made me irrationally frustrated. 
Plus the dependency hell I found in npm and its contemporaries to be brutal. 
I found my dependency graph to be a tangled web which in some cases included what I felt were intrusive telemetry. Especially with deck.gl.

I fumbled around testing Godot because I wondered if a game engine would provide a better user experience.

I decided against that.

I went to slint. I then realized the target market for it may be slimmer because I'm asking for an install to desktop which has it's own downsides.

Dioxus is where I landed. It isn't the most mature, but serious organizations use it so I don't have too many concerns of it just evaporating.

Gumware flows to the api which in essence is just an axum webserver which can control gumd.

## Gumd 
Gumd ingests data targets. Targets can be bulk downloads. Targets can be trails of unstructured data like webpages. Right now the trails exist
as a yaml file which defines a chron like job to retrieve documents. You can do one off's too. Gumd is rust. It uses sqlite as not only a store 
but a FIFO like queue to send jobs.

It sends jobs to a deno playwright worker (of which there are a few). I decided I needed to integrate deno because playwright. Unfortunately
a lot of webpages use js. There is fantoccini in Rust, there is a chromium crate. None have the maturity of playwright. I decided against
using python because of the data chunking abilities and if I had to choose to either do Typescript or Python I choose Typescript. I also chose 
Deno because of the security implications around a pure nodejs implementation. Deno is more security aware. Though I'm very aware sneaky dicks
still can push bad juju upon my system through dependencies. It to me seems more prudent to have deno.

Deno workers grab work pushed to them. Deno workers can do steps. These steps, or "job specifications" have deno do things like click buttons,
log in, go to pages to get data. So jobs aren't limited to single captures. This is a manual process because trying to grab webpages is a pain.
Users would be encouraged to do recon through something like Caido and see what valid workflows are before drafting job specifications.

Deno workers then send to the gomitm proxy. The proxy does a lot under the hood, and I like the idea that the deno workers running through the
proxy can block trackers among other things. Chunking out through the gomitm proxy also allows me to stop ddosing attempts.

You likely realized I'm using golang instead of the python mitm crate. I was using the python mitm crate at first. 
Outside of again just not wanting to work with python, I felt more at home with the design and capabilities of a golang proxy over a python one.  
Eventually I will be working on an in house proxy called gumitm in Rust, but that is a ways out.

## Capture Core

When the gomitm proxy receives flows and sessions through the deno worker it sends data to the system's capture core. Capture assembles data coming 
from the gomitm proxy. Structure and unstructured data, it re-assemble data. Data here has two paths.

### Path 1: big ass files
I don't want to spool big ass files to pieces on the disk. It'd be too long and ultimately dumb. So instead I stream large files into minio through .part pieces. 
While I have to keep a certain amount of pieces in memory, I'm not sitting and creating a 20 million line file through pure spooling.

### Path 2: not big ass files
Files that are big as hell do get spooled in a sense in memory. Files that aren't stupid large get written to a rolling warc writer. I have written the warc
implementation myself. This is an unfortunate evil as streaming single pieces of webpages into minio directly sucks. You'd need coordination that I don't want to
implement because minio part streaming makes it so parts have to be at least 5MB when not the end. From gomitm I fet flowes and sessions. Flows are pieces of a webpage, and sessiona re the webpage itself. 