### Object Storage Service

A simple distributed object storage system implemented in Rust.

#### Purpose
This project provides a basic implementation of an object storage service. It is designed to handle binary data (objects) across multiple storage nodes, coordinated by a central gateway.

#### Architecture
The system consists of two main components:
- **Gateway**: The entry point for clients. It provides a RESTful API to upload and download objects. It handles the distribution of objects to storage nodes.
- **Node**: A storage service that actually holds the data on disk. Multiple nodes can be deployed to provide distributed storage.

#### Features
- Simple REST API for object management.
- Multi-node storage distribution.
- Dockerized setup for easy deployment.

#### Quick Start

##### Prerequisites
- Docker and Docker Compose installed.

##### Running the system
To start the gateway and 3 storage nodes, run:
```bash
docker-compose up --build
```

The gateway will be available at `http://localhost:8080`.

#### Usage Examples

##### Upload an object
```bash
curl -F "file=@path/to/your/file.txt" http://localhost:8080/objects
```
The response will be a JSON containing the object ID:
```json
{"id": "some-unique-id"}
```

##### Download an object
Replace `<ID>` with the ID received from the upload:
```bash
curl http://localhost:8080/objects/<ID>
```

#### Running Tests
To run the automated test script (requires `jq`):
```bash
./test_object_storage.sh
```
